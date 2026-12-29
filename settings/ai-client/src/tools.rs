// Keep permission and operation identities independent of the model-facing prose.
// Anything outside the domain's explicit read list needs a native confirmation.
pub struct Domain {
    pub name: &'static str,
    pub reads: &'static [&'static str],
    pub actions: &'static [&'static str],
    pub help: &'static str,
}

impl Domain {
    pub fn operations(&self) -> impl Iterator<Item = &'static str> {
        self.reads.iter().chain(self.actions).copied()
    }
    pub fn confirm(&self, op: &str, local: bool) -> bool {
        !self.reads.contains(&op)
            || (!local
                && !matches!(self.name, "files" | "docs" | "browser")
                && !matches!(
                    (self.name, op),
                    ("settings", "pages" | "propose-resolution")
                ))
    }
}

macro_rules! domain {
    ($name:literal, [$($read:literal),*], [$($action:literal),*], $help:literal) => {
        Domain { name: $name, reads: &[$($read),*], actions: &[$($action),*], help: $help }
    };
}

pub const DOMAINS: &[Domain] = &[
    domain!(
        "files",
        ["roots", "list", "read", "info", "find", "semantic-search"],
        [
            "copy",
            "move",
            "rename",
            "trash",
            "mkdir",
            "create-text",
            "reveal"
        ],
        "For semantic-search set target to a short natural language query, not a path. Use roots then list for approved folders. Absolute target, value is a new absolute destination, plain text for create-text or a filename fragment for find."
    ),
    domain!(
        "settings",
        ["pages", "inspect", "display-modes", "propose-resolution"],
        [
            "open",
            "panel",
            "wifi",
            "networking",
            "bluetooth-power",
            "set-power-profile",
            "dim-after",
            "display-off-after",
            "suspend-after",
            "adjust-volume",
            "adjust-brightness",
            "toggle-mute",
            "set-brightness",
            "set-text-scale"
        ],
        "Use pages for page IDs. inspect and open take a page. display-modes lists monitors. propose-resolution offers a picker, target WIDTHxHEIGHT and optional Hz, value connector. Timers take target ac/battery and minutes 0-1440 in value. Other targets are a boolean, percentage, delta or power profile."
    ),
    domain!(
        "audio",
        ["status", "devices"],
        [
            "volume",
            "mute",
            "microphone-volume",
            "microphone-mute",
            "default-output",
            "default-input",
            "balance"
        ],
        "status gives default devices. devices lists all. Use target 0-100 for volume, true or false for mute, -1 to 1 for balance. Use exact device description for default input/output."
    ),
    domain!(
        "appearance",
        ["status"],
        [
            "wallpaper",
            "layout",
            "color-scheme",
            "window-previews",
            "hot-corner",
            "dynamic-workspaces",
            "show-desktop-button",
            "tiling-gap",
            "reset-tiling"
        ],
        "Wallpaper target is an approved image path, optional connector in value. Target layout uflinux/eleven/gate/gnome/ubuntu, color-scheme dark/light, gap 0-128, other switches true/false."
    ),
    domain!(
        "pointing",
        ["status"],
        [
            "speed",
            "left-handed",
            "natural-scroll",
            "tap",
            "disable-while-typing",
            "reset"
        ],
        "Target mouse, touchpad, trackpoint or trackball. Value true/false or speed from -1 to 1."
    ),
    domain!(
        "network",
        ["status", "connections", "bluetooth", "vpn"],
        [
            "scan",
            "connect",
            "disconnect",
            "auto-connect",
            "bluetooth-scan",
            "bluetooth-stop-scan",
            "bluetooth-connect",
            "bluetooth-disconnect",
            "vpn-connect",
            "vpn-disconnect"
        ],
        "Use exact network, paired device or tunnel name in target. auto-connect also needs boolean value. Credentials and pairing stay in Settings."
    ),
    domain!(
        "capture",
        ["status"],
        [
            "open",
            "screenshot",
            "record",
            "stop",
            "default-target",
            "reset",
            "format",
            "cursor",
            "delay",
            "fps",
            "clipboard",
            "flash"
        ],
        "UFlinux Screen Capture. Screenshot or record target screen/window/area. Format png/jpeg/webp, delay 0-30 seconds, fps 1-240. Never read or send captured data."
    ),
    domain!(
        "printing",
        ["status"],
        [
            "enable",
            "disable",
            "start",
            "stop",
            "default-printer",
            "test-page",
            "scanner"
        ],
        "Use target queue name for default-printer or test-page. scanner opens Document Scanner."
    ),
    domain!(
        "remote-desktop",
        ["status"],
        ["open", "start", "stop", "enable", "disable"],
        "UFlinux Remote Desktop service. Enable changes autostart, start is temporary. Only operate when explicitly requested."
    ),
    domain!(
        "desktop",
        ["apps", "windows"],
        [
            "launch",
            "shortcut",
            "focus",
            "minimize",
            "maximize",
            "restore",
            "close",
            "workspace",
            "move-to-workspace",
            "overview",
            "show-desktop",
            "snap",
            "applications",
            "start-menu",
            "search"
        ],
        "apps searches installed launchers. launch and shortcut use a desktop ID. Window actions use window ID. workspace uses zero-based workspace number. move-to-workspace uses window ID and workspace in value."
    ),
    domain!(
        "software",
        [
            "search",
            "installed",
            "details",
            "status",
            "updates",
            "flatpaks"
        ],
        [
            "open",
            "refresh",
            "install",
            "remove",
            "update",
            "install-flatpak",
            "update-flatpak",
            "remove-flatpak"
        ],
        "UFlinux Software. Target is one exact APK name or Flatpak name/arch/branch. Flatpak installs take an official remote in value. No target for status, updates, flatpaks, refresh or open."
    ),
    domain!(
        "diagnostics",
        [
            "system",
            "memory",
            "uptime",
            "cpu",
            "gpu",
            "storage",
            "temperatures",
            "graphics",
            "battery"
        ],
        ["open", "processes", "disks"],
        "System Information. gpu identifies graphics cards. open starts System Information, processes opens Mission Center, disks opens Disks."
    ),
    domain!(
        "docs",
        ["search", "read"],
        [],
        "Use a topic or a docs.uflinux.org page URL. Cite the source."
    ),
    domain!(
        "browser",
        ["share", "read"],
        [
            "open", "find", "follow", "focus", "reload", "back", "forward", "close"
        ],
        "Open UFlinux Web Browser. share lets the user grant one tab. Other operations require that grant in target, value is text or a link URL."
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_has_unique_operations_and_guards_changes() {
        let mut names = std::collections::HashSet::new();
        for d in DOMAINS {
            assert!(names.insert(d.name));
            let mut ops = std::collections::HashSet::new();
            for op in d.operations() {
                assert!(ops.insert(op));
                assert_eq!(d.confirm(op, true), d.actions.contains(&op));
                if d.actions.contains(&op) {
                    assert!(d.confirm(op, false));
                }
            }
            assert!(d.confirm("unknown", true));
            if !matches!(d.name, "browser" | "files" | "docs") {
                for op in d.reads {
                    if !matches!((d.name, *op), ("settings", "pages" | "propose-resolution")) {
                        assert!(d.confirm(op, false));
                    }
                }
            }
        }
        println!(
            "{} domains, {} operations",
            names.len(),
            DOMAINS
                .iter()
                .map(|d| d.operations().count())
                .sum::<usize>()
        );
    }
}
