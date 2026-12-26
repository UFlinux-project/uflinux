use super::{Choice, Color, Palette, Surface};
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
                ("overview-bg-color", self.window),
                ("overview-fg-color", self.text),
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
        let enabled = self.transparent(glass);
        if gtk4 && (enabled || mask || !self.stock()) {
            self.surfaces(&mut css, dark, enabled, mask);
        } else if !gtk4 && self.base() >= 7 {
            writeln!(
                css,
                "headerbar, button:not(.close):not(.minimize):not(.maximize):not(.titlebutton), entry, popover {{ border-radius: {}px; }}",
                self.radii().1
            )
            .unwrap();
        }
        css
    }

    fn radii(&self) -> (u8, u8) {
        match self.base() {
            7 => (0, 0),
            8 => (8, 4),
            9 => (14, 8),
            10 => (18, 10),
            _ => (14, 9),
        }
    }

    fn surfaces(&self, css: &mut String, dark: bool, enabled: bool, mask: bool) {
        use Surface::*;
        let palette = self.palette(dark);
        css.push_str("@media not (prefers-contrast: more) {\n");
        let (radius, control) = self.radii();
        if self.base() >= 7 || mask {
            // A single outside shadow frames the surface without a bright
            // inset edge bleeding through translucent content.
            let outer_shadow = match self.base() {
                7 => "0 2px 5px alpha(black,.14)",
                8 => "0 6px 20px alpha(black,.16)",
                9 => "0 10px 24px alpha(black,.20)",
                10 => "0 8px 26px alpha(black,.18)",
                _ => "0 4px 16px alpha(black,.20)",
            };
            writeln!(css,"window.csd:not(.maximized):not(.fullscreen):not(.tiled):not(.uflinux-panel):not(.start-shell):not(.status-shell):not(.uflinux-notification-window):not(.uflinux-osd-window):not(.uf-wallpaper).background,
            dialog > .dialog, dialog > floating-sheet > sheet, .setup-panel.signin, .uflinux-popup-card, .uflinux-notification-window .uflinux-notification-card:not(.urgent), .uflinux-osd-card, popover > contents {{ border-radius:{radius}px; box-shadow:{outer_shadow}; outline: none; }}
            .card, .boxed-list, button:not(.close):not(.minimize):not(.maximize):not(.titlebutton):not(.image-button):not(.circular):not(.flat), entry, searchentry {{border-radius:{control}px;}}
            window > headerbar.titlebar {{border-top-left-radius:{radius}px; border-top-right-radius:{radius}px;}}").unwrap();
        }
        // Only the content header gets a separate tint. The sidebar pane
        // paints one continuous background behind its title and list.
        let header = if enabled { palette.opacity(Header) } else { 1. };
        let filter = if header < 1. { "blur(12px)" } else { "none" };
        writeln!(css,"navigation-split-view .content-pane toolbarview > .top-bar, overlay-split-view .content-pane toolbarview > .top-bar {{
            background-color: alpha(var(--headerbar-bg-color, @theme_bg_color), {header:.2});
            background-image: none; backdrop-filter: {filter}; border-radius: 0; box-shadow: none;
        }}
        navigation-split-view > .sidebar-pane toolbarview > .top-bar,
        overlay-split-view > .sidebar-pane toolbarview > .top-bar,
        navigation-split-view toolbarview > .top-bar headerbar, overlay-split-view toolbarview > .top-bar headerbar {{
            background: transparent; backdrop-filter: none; border-radius: 0; box-shadow: none;
        }}").unwrap();
        css.push_str(
            "taboverview > .overview > .top-bar, taboverview > .overview > .top-bar headerbar {
            background: transparent; backdrop-filter: none; box-shadow: none;
        }
        taboverview tabthumbnail .card picture { border-radius: inherit; }\n",
        );
        if enabled || mask {
            // Files also has a nested split for previews. Only the outer
            // content pane needs its window backing moved below the header.
            css.push_str(
                "window#settings-window, window.uflinux-sidebar-window { background-color: transparent; }
            #settings-window navigation-split-view > .content-pane,
            #settings-window .settings-sidebar,
            .uflinux-sidebar-window taboverview > widget > overlay-split-view > .content-pane {
                background: transparent; backdrop-filter: none; box-shadow: none; border: none;
            }\n",
            );
            for (role, selector, var) in [
                (
                    Window,
                    "window.background.csd:not(.activities):not(.uf-dock):not(.uf-wallpaper):not(.uflinux-notification-window):not(.uflinux-osd-window):not(.uflinux-panel):not(.start-shell):not(.uflinux-settings):not(.uflinux-sidebar-window):not(#settings-window), #settings-window navigation-split-view > .content-pane navigation-view-page > toolbarview > :not(.top-bar), #settings-window navigation-split-view > navigation-view, .uflinux-sidebar-window taboverview > widget > overlay-split-view > .content-pane > toolbarview > :not(.top-bar)",
                    "window",
                ),
                (
                    Content,
                    ".view:not(:selected), textview.view > text, .background .content-view",
                    "view",
                ),
                (
                    Sidebar,
                    "navigation-split-view > .sidebar-pane, overlay-split-view > .sidebar-pane",
                    "sidebar",
                ),
                (Overview, "taboverview > .overview", "overview"),
                (Header, "headerbar:not(.flat)", "headerbar"),
                (Card, ".card, .boxed-list", "card"),
                (
                    Menu,
                    "popover > contents, popover.uflinux-popup-surface > contents",
                    "popover",
                ),
                (
                    Dialog,
                    "window.dialog.background, dialog > .dialog, dialog > floating-sheet > sheet, .dialog-sheet",
                    "dialog",
                ),
                (
                    Control,
                    "entry:not(.error):not(.warning), searchentry, button:not(.close):not(.minimize):not(.maximize):not(.titlebutton):not(.image-button):not(.flat):not(.panel-icon):not(.panel-task):not(.search-box):not(.show-desktop):not(.suggested-action):not(.destructive-action):not(:hover):not(:active):not(:checked):not(.circular)",
                    "card",
                ),
                (Taskbar, ".uflinux-panel", "window"),
                (Quick, ".uflinux-popup-card", "window"),
                (Start, ".uflinux-start-menu .start-card", "window"),
                (
                    Search,
                    ".uflinux-start-menu .start-card.search-surface",
                    "window",
                ),
                (
                    Notification,
                    ".uflinux-notification-window .uflinux-notification-card, popover.uflinux-clock-popup > contents",
                    "window",
                ),
                (Osd, ".uflinux-osd-card", "window"),
                (Login, ".setup-panel.signin", "window"),
            ] {
                if matches!(role, Control | Content | Card | Dialog)
                    && self.base() < 7
                    && palette.level(role) == 0
                    && !mask
                {
                    continue;
                }
                let opacity = if enabled { palette.opacity(role) } else { 1. };
                let filter = if opacity < 1. { "blur(12px)" } else { "none" };
                writeln!(css,"{selector} {{ background-color: alpha(var(--{var}-bg-color, @theme_bg_color), {opacity:.2}); backdrop-filter: {filter}; }}").unwrap();
            }
            // Start and Search share a ListView. Popup lists sit directly on
            // their enclosing surface, including when masking startup CSS.
            // Leave row backgrounds alone for hover, focus and selection.
            css.push_str(
                ".uflinux-start-menu listview.start-apps,
                .uflinux-popup-card listview.view:not(:selected), .uflinux-popup-card gridview.view:not(:selected),
                popover listview.view:not(:selected), popover gridview.view:not(:selected),
                .uflinux-clock-card calendar.view:not(:selected), .uflinux-clock-card listview.uflinux-notification-list:not(:selected) {
                    background: transparent; backdrop-filter: none;
                }\n",
            );
        }
        css.push_str("}\n");
    }

    pub fn browser_css(&self) -> String {
        self.browser_chrome(false)
    }
    pub fn browser_chrome(&self, glass: bool) -> String {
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
            if self.transparent(glass) && !self.stock() {
                use Surface::*;
                for (key, col, role) in [
                    ("window", p.window, Window),
                    ("view", p.view, Content),
                    ("sidebar", p.sidebar, Sidebar),
                    ("secondary-sidebar", p.header, Sidebar),
                    ("headerbar", p.header, Header),
                    ("toolbar", p.header, Header),
                    ("tabbar", p.sidebar, Header),
                    ("entry", p.view, Control),
                    ("card", p.card, Card),
                    ("menu", p.card, Menu),
                ] {
                    let alpha = (p.opacity(role) * 255.).round() as u8;
                    writeln!(
                        css,
                        "--gnome-{key}-background: {}{alpha:02x} !important;",
                        String::from(col)
                    )
                    .unwrap();
                }
            }
            css.push_str("} }\n");
        }
        css
    }
}
