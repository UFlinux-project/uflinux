//! The Settings search index, and the ranking that answers a query with it.
//!
//! This is the one table both interfaces search. The Settings window shows its
//! results as a list; the plain GTK copy of the same pages jumps to the best one,
//! and until now it kept its own keyword strings, which meant the two could
//! disagree about what a word means and one of them had no entry for Bluetooth at
//! all. Entries are built once per process, from the catalogue as it reads at that
//! moment: changing the interface language restarts the process, so an entry is
//! never left holding a label in a language the user has stopped using.

use crate::{app::PAGES, widgets::tr};
use settings_core::Displays;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Destination {
    pub page: &'static str,
    pub target: &'static str,
}

const fn mark(s: &str) -> &str {
    s
}

// Page id, displayed result, native row/group title or stack child, aliases.
#[rustfmt::skip]
pub const SETTINGS: &[(&str,&str,&str,&str)] = &[
    ("graphics", mark("Graphics"), "", mark("gpu applications graphics card power saving high performance integrated discrete graphics prime offload")),
    ("network", mark("Wi-Fi"), "wifi", mark("wifi wireless internet scan hidden enterprise dns proxy routes addressing")),
    ("network", mark("Ethernet"), "ethernet", mark("wired lan internet dns proxy ip address routes")),
    ("bluetooth", mark("Search for Devices…"), "bluetooth-scan", mark("add device pair scan connect devices headphones earbuds radio noise cancelling anc")),
    ("bluetooth", mark("Receive Files"), "bluetooth-receive", mark("send transfer obex sharing")),
    ("haptics", mark("Buttplug"), "", mark("haptics vibration sensors gamepad server Lovense")),
    ("pointing-devices", mark("Pointing Devices"), "", mark("mouse touchpad trackpoint trackball graphics tablet stylus acceleration flat adaptive pointer speed natural scrolling")),
    ("pointing-devices", mark("Mouse"), "mouse", ""),
    ("pointing-devices", mark("Touchpad"), "touchpad", ""),
    ("pointing-devices", mark("Trackpoint"), "trackpoint", ""),
    ("pointing-devices", mark("Trackball"), "trackball", ""),
    ("pointing-devices", mark("Graphics Tablet"), "graphics-tablet", ""),
    ("network", mark("VPN"), "vpn", mark("wireguard import tunnel")),
    ("displays", mark("Display arrangement"), "Display layout", mark("monitors screen position layout drag")),
    ("displays", mark("Resolution and refresh rate"), "Resolution and refresh rate", mark("screen frequency hz")),
    ("displays", mark("Scale"), "Scale", mark("zoom dpi size")),
    ("displays", mark("Orientation"), "Orientation", mark("rotation rotate")),
    ("displays", mark("Variable refresh rate"), "Variable refresh rate", mark("vrr adaptive sync")),
    ("displays", mark("High dynamic range (HDR)"), "High dynamic range (HDR)", mark("hdr10")),
    ("displays", mark("Brightness"), "Brightness", mark("backlight ddc")),
    ("audio", mark("Output volume"), "output", mark("sound speakers headphones mute balance playback")),
    ("audio", mark("Microphone"), "input", mark("sound mic input volume mute recording")),
    ("audio", mark("Mute microphone"), "Mute microphone", mark("mic input")),
    ("audio", mark("Mute output"), "Mute output", mark("sound speakers")),
    ("audio", mark("Device profiles"), "Device profiles", mark("sound cards output")),
    ("audio", mark("Application volume"), "Applications", mark("mixer stream playback")),
    ("ai", mark("UFlinux AI"), "UFlinux AI", mark("assistant wizard chat provider model semantic vector folders search cloud local remote")),
    ("power", mark("Battery"), "Battery", mark("charge energy")),
    ("power", mark("Power mode"), "Power mode", mark("saver balanced performance profile tlp")),
    ("power", mark("Power limits"), "Power limits", mark("tdp power cap watt watts cpu gpu rapl")),
    ("power", mark("Power button"), "Power button", mark("press shutdown suspend")),
    ("power", mark("Inactivity"), "Inactivity", mark("idle sleep dim screen suspend timeout displays")),
    ("performance", mark("CPU vulnerability mitigations"), mark("Workarounds for CPU vulnerabilities"), mark("vulnerabilities speculative spectre meltdown security speed slowdown restart")),
    ("performance", mark("Startup menu"), "Show the boot menu", mark("boot recovery console firmware")),
    ("default-apps", mark("Web browser"), "Web browser", mark("internet http https")),
    ("default-apps", mark("Email"), "Email", mark("mail mailto")),
    ("default-apps", mark("File manager"), "File manager", mark("files folders directory")),
    ("default-apps", mark("Text"), "Text", mark("editor documents")),
    ("default-apps", mark("PDF"), "PDF", mark("viewer documents")),
    ("default-apps", mark("Images"), "Images", mark("photos pictures")),
    ("default-apps", mark("Music"), "Music", mark("player audio")),
    ("default-apps", mark("Video"), "Video", mark("player movies")),
    ("default-apps", mark("Other file types"), "Other file types", mark("mime associations extensions")),
    ("language", mark("Display language"), "Display language", mark("language locale translation")),
    ("language", mark("Regional formats"), "Regional formats", mark("region date number format currency")),
    ("language", mark("Keyboard layout"), "Keyboard layout", mark("keyboard layout variant input")),
    ("datetime", mark("Automatic date and time"), "Automatic date and time", mark("clock sntp synchronization sync")),
    ("datetime", mark("Time zone"), "Region / city", mark("timezone region city")),
    ("datetime", mark("Time servers"), "Time servers", mark("ntp sntp")),
    ("datetime", mark("Manual date and time"), "Manual date and time", mark("clock calendar set time")),
    ("users", mark("My Account"), "My Account", mark("edit profile password change name")),
    ("users", mark("Other users"), "Other users", mark("manage add remove user accounts administrator standard role")),
    ("users", mark("Sign-in screen"), "Sign-in screen", mark("login privacy hide accounts username lock screen Moonlight")),
    ("users", mark("Sign-in background"), "Sign-in background", mark("login wallpapers pictures greeter")),
    ("appearance", mark("Style"), "Style", mark("theme dark light color scheme")),
    ("appearance", mark("Themes"), "Themes", mark("colors presets custom palette import export")),
    ("appearance", mark("Accent color"), "Accent color", mark("highlight swatches")),
    ("appearance", mark("Blur and transparency"), "Blur and transparency", mark("effects translucent glass")),
    ("appearance", mark("Flatpak themes"), "Flatpak themes", mark("application colors")),
    ("users", mark("Sign-in theme"), "Sign-in theme", mark("login greeter colors")),
    ("appearance", mark("Font rendering"), "Font rendering", mark("font text smoothing hinting natural balanced sharp")),
    ("appearance", mark("Text size"), "Text size", mark("text scaling larger smaller fonts")),
    ("appearance", mark("Background"), "Background", mark("wallpaper desktop picture solid color photo")),
    ("appearance", mark("Image fit"), "Fit", mark("crop stretch tile")),
    ("appearance", mark("Desktop layout"), "Desktop layout", mark("taskbar dock position auto hide global menu UFlinux Eleven Gate GNOME Ubuntu")),
    ("desktop", mark("Move and resize windows"), "Move and resize windows", mark("animation snapping")),
    ("desktop", mark("Search"), "Search", mark("files apps launcher box icon hidden")),
    ("desktop", mark("Show search in Start menu"), "Show search in Start menu", mark("launcher box hide show")),
    ("desktop", mark("Overview button"), "Overview button", mark("windows spread super tab")),
    ("desktop", mark("Show desktop button"), "Show desktop button", mark("minimize restore super d")),
    ("desktop", mark("Running apps"), "Running apps", mark("current all taskbar workspaces")),
    ("desktop", mark("Include files"), "Include files", mark("documents folders index")),
    ("desktop", mark("Include hidden files"), "Include hidden files", mark("dotfiles")),
    ("desktop", mark("Search file contents"), "Search file contents", mark("index full text")),
    ("desktop", mark("Desktops"), "Desktops", mark("dynamic single virtual workspaces")),
    ("desktop", mark("Open Overview from a hot corner"), "Open Overview from a hot corner", mark("overview mouse")),
    ("desktop", mark("Hot corner"), "Hot corner", mark("position top left right bottom")),
    ("desktop", mark("Corner delay (ms)"), "Corner delay (ms)", mark("delay milliseconds")),
    ("desktop", mark("Reduced motion"), "Reduced motion", mark("animation accessibility software rendering")),
    ("desktop", mark("Open windows"), "Open windows", mark("animations")),
    ("desktop", mark("Close windows"), "Close windows", mark("animations")),
    ("desktop", mark("Minimize and restore"), "Minimize and restore", mark("animations")),
    ("desktop", mark("Switch desktops"), "Switch desktops", mark("workspace animation slide")),
    ("desktop", mark("Overview"), "Overview", mark("spread windows animation")),
    ("desktop", mark("Shell popups"), "Shell popups", mark("menu animation")),
    ("tiling", mark("Tiling flyout"), "Tiling flyout", mark("snap layouts windows drag top assistant")),
    ("tiling", mark("Show drag indicator"), "Show drag indicator", mark("window tiling guide")),
    ("tiling", mark("Activation sensitivity"), "Activation sensitivity", mark("tiling trigger")),
    ("tiling", mark("Placement preview"), "Placement preview", mark("snap highlight")),
    ("tiling", mark("Window gaps"), "Window gaps", mark("space padding margins")),
    ("tiling", mark("Open with Super+Z"), "Open with Super+Z", mark("keyboard shortcut snap layouts")),
    ("tiling", mark("Layouts"), "Layouts", mark("custom layout editor create tiles split")),
    ("screen-capture", mark("Screenshots"), "Screenshots", mark("print screen")),
    ("screen-capture", mark("Image format"), "Image format", mark("screenshot png webp jpeg")),
    ("screen-capture", mark("Save location"), "Save location", mark("screenshot folder recording directory path")),
    ("screen-capture", mark("Copy to clipboard"), "Copy to clipboard", mark("screenshot paste")),
    ("screen-capture", mark("Include mouse cursor"), "Include mouse cursor", mark("pointer screenshot")),
    ("screen-capture", mark("Flash screen when capturing"), "Flash screen when capturing", mark("flash screenshot")),
    ("screen-capture", mark("Delay before capture"), "Delay before capture (seconds)", mark("timer screenshot")),
    ("screen-capture", mark("Capture target"), "Capture target", mark("area window recording")),
    ("screen-capture", mark("Audio source"), "Audio", mark("microphone recording")),
    ("appearance", mark("Window previews"), "Window previews", mark("taskbar thumbnails alt tab")),
    ("screen-capture", mark("Video quality"), "Video quality", mark("recording bitrate")),
    ("screen-capture", mark("Frame rate"), "Frame rate (frames per second)", mark("fps video recording")),
    ("screen-capture", mark("Screen recording"), "Screen recording", mark("video audio capture")),
    ("screen-capture", mark("Advanced recording"), "Advanced", mark("video codec container encoding")),
    ("screen-capture", mark("Recorder backend"), "Backend", mark("gpu screen recorder")),
    ("screen-capture", mark("Keyboard shortcuts"), "Keyboard shortcuts", mark("printscreen keys")),
    ("remote-desktop", mark("Share this desktop"), "Share this desktop", mark("rdp connect server")),
    ("remote-desktop", mark("Moonlight"), "Moonlight", mark("gamestream pin pairing streaming")),
    ("remote-desktop", mark("Connectivity"), "Connectivity", mark("rdp port web https")),
    ("remote-desktop", mark("Certificate"), "Certificate", mark("tls key security")),
    ("remote-desktop", mark("Codecs"), "Codecs", mark("video compression hardware acceleration")),
    ("remote-desktop", mark("Sessions"), "Sessions", mark("connected clients disconnect")),
    ("printing", mark("Printers"), "Printers", mark("printer cups queue add test page")),
    ("printing", mark("Scanners"), "Scanners", mark("scan document sane")),
    ("printing", mark("Sharing and discovery"), "Sharing and discovery", mark("printer network share")),
    ("graphics", mark("Frame scheduler"), "Frame scheduler", mark("gpu desktop rendering frame pacing adaptive mutter immediate refresh rate latency")),
    ("graphics", mark("NVIDIA Graphics"), "nvidia", ""),
    ("graphics", mark("NVIDIA driver"), mark("Install the NVIDIA driver"), mark("gpu graphics nouveau open kernel module turing cuda geforce quadro")),
    ("graphics", mark("NVIDIA graphics cards"), "NVIDIA graphics cards", mark("gpu hardware compatibility")),
    ("about", mark("Hardware"), "Hardware", mark("system information memory ram processor cpu storage")),
    ("about", mark("Software"), "Software", mark("distribution linux kernel version")),
    ("about", mark("Graphics"), "Graphics", mark("renderer displays monitors")),
];

pub struct Entry {
    pub destination: Destination,
    pub name: String,
    pub parent: String,
    label: String,
    words: String,
}
pub fn normalize(text: &str) -> String {
    text.to_lowercase()
        .replace(['‐', '‑', '-'], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
pub fn index() -> Vec<Entry> {
    let mut entries = Vec::new();
    for &(page, title, _) in PAGES {
        let parent = tr(title).to_string();
        let mut add = |title: &str, target, aliases: &str| {
            let name = tr(title).to_string();
            let label = normalize(&name);
            let words = normalize(&format!(
                "{label} {title} {} {aliases} {parent}",
                tr(aliases)
            ));
            entries.push(Entry {
                destination: Destination { page, target },
                name,
                parent: parent.clone(),
                label,
                words,
            });
        };
        add(title, "", page);
        for &(id, label, target, aliases) in SETTINGS {
            if id == page {
                add(label, target, aliases);
            }
        }
    }
    entries
}

// One insertion, deletion, substitution or transposition. Bound the work on
// pasted text and avoid fuzzy matches for short terms like IP or VRR.
fn close(a: &str, b: &str) -> bool {
    if a.len() < 5 || a.len().abs_diff(b.len()) > 1 || !a.is_ascii() || !b.is_ascii() {
        return false;
    }
    let (a, b) = if a.len() >= b.len() {
        (a.as_bytes(), b.as_bytes())
    } else {
        (b.as_bytes(), a.as_bytes())
    };
    let i = a.iter().zip(b).take_while(|(a, b)| a == b).count();
    if a.len() != b.len() {
        return a[i + 1..] == b[i..];
    }
    i == a.len()
        || a[i + 1..] == b[i + 1..]
        || (i + 1 < a.len() && a[i] == b[i + 1] && a[i + 1] == b[i] && a[i + 2..] == b[i + 2..])
}
pub fn rank(entries: &[Entry], query: &str) -> Vec<usize> {
    if query.len() > 512 {
        return vec![];
    }
    let query = normalize(query);
    if query.is_empty() {
        return vec![];
    }
    let mut results = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        let score = if e.label == query {
            0
        } else if e.label.starts_with(&query) {
            1
        } else {
            let score = query
                .split_whitespace()
                .map(|q| {
                    if e.label.split_whitespace().any(|w| w == q) {
                        2
                    } else if e.words.split_whitespace().any(|w| w == q) {
                        3
                    } else if e.words.split_whitespace().any(|w| w.starts_with(q)) {
                        4
                    } else if e.words.contains(q) {
                        5
                    } else if e.words.split_whitespace().any(|w| close(q, w)) {
                        6
                    } else {
                        7
                    }
                })
                .max()
                .unwrap_or(7);
            if score == 7 {
                continue;
            }
            score
        };
        results.push((score, i));
    }
    results.sort_unstable();
    results.into_iter().map(|(_, i)| i).collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DisplayTargets {
    hdr: bool,
    vrr: bool,
}

impl DisplayTargets {
    pub fn new(displays: &Displays) -> Self {
        Self {
            hdr: displays.available && !displays.outputs.is_empty(),
            vrr: displays.available && displays.outputs.iter().any(|o| o.adaptive_sync_control),
        }
    }

    pub fn includes(self, destination: Destination) -> bool {
        match destination.target {
            "Variable refresh rate" => self.vrr,
            "High dynamic range (HDR)" => self.hdr,
            _ => true,
        }
    }
}

impl Destination {
    pub fn capable_monitor<'a>(
        self,
        displays: &'a Displays,
        selected: Option<&str>,
    ) -> Option<&'a str> {
        if !displays.available {
            return None;
        }
        displays
            .outputs
            .iter()
            .filter(|o| match self.target {
                "Variable refresh rate" => o.adaptive_sync_control,
                "High dynamic range (HDR)" => o.hdr_control,
                _ => false,
            })
            .min_by_key(|o| (Some(o.name.as_str()) != selected, !o.enabled))
            .map(|o| o.name.as_str())
    }
}
