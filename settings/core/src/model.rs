use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Window layouts and the gap shared by adjacent tiles.
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowTiling {
    pub gaps: u32,
    pub tiling: crate::tiling::Tiling,
}

impl WindowTiling {
    pub fn validate(&self) -> Result<(), String> {
        if self.gaps > 128 {
            return Err(crate::mark("Window gaps must be between 0 and 128 pixels").into());
        }
        self.tiling.validate()
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub network: Network,
    #[serde(default)]
    pub bluetooth: Bluetooth,
    #[serde(default)]
    pub haptics: crate::haptics::State,
    #[serde(default)]
    pub vpn: Vpn,
    pub audio: Audio,
    pub displays: Displays,
    pub appearance: Appearance,
    #[serde(default)]
    pub theme: crate::theme::Preferences,
    #[serde(default)]
    pub glass_available: bool,
    #[serde(default)]
    pub high_contrast: bool,
    pub datetime: DateTime,
    #[serde(default)]
    pub power: Power,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_limits: Option<crate::power_limits::Status>,
    #[serde(default)]
    pub idle: crate::power::IdlePolicy,
    #[serde(default)]
    pub localization: uflinux_locale::Preferences,
    #[serde(default)]
    pub boot: Boot,
    #[serde(default)]
    pub hide_accounts: bool,
    #[serde(default)]
    pub window_tiling: WindowTiling,
    #[serde(default)]
    pub pointing: crate::pointing::State,
    #[serde(default)]
    pub screen_capture: ScreenCapture,
    /// Probed from the capture backend at startup; runtime-only and never persisted.
    #[serde(default)]
    pub capture_capabilities: CaptureCapabilities,
    /// Remote Desktop (IronRDP/RDS) view. Absent from a snapshot produced by a
    /// daemon without the rds package, in which case the page shows it as not
    /// installed rather than failing to parse the whole state.
    #[serde(default)]
    pub rdp: Rdp,
    /// Printing and scanning view. Absent from a snapshot produced by a daemon
    /// without the printing stack, in which case the page shows it as not
    /// installed rather than failing to parse the whole state.
    #[serde(default)]
    pub printing: Printing,
    /// NVIDIA driver view. Absent from a snapshot produced by a daemon without
    /// the nvidia page, in which case the page shows the driver as unavailable
    /// rather than failing to parse the whole state.
    #[serde(default)]
    pub nvidia: Nvidia,
    pub about: BTreeMap<String, String>,
    pub error: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Network {
    pub available: bool,
    pub state: String,
    pub offline: bool,
    pub technologies: Vec<Technology>,
    pub services: Vec<Service>,
    pub authentication: Option<AuthRequest>,
    pub portal: Option<String>,
    pub wifi_hardware_blocked: bool,
    pub wifi_software_blocked: bool,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Technology {
    pub path: String,
    pub kind: String,
    pub powered: bool,
    pub connected: bool,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Service {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub state: String,
    pub security: Vec<String>,
    pub strength: u8,
    pub favorite: bool,
    pub autoconnect: bool,
    pub interface: String,
    pub address: String,
    pub ipv4: BTreeMap<String, String>,
    pub ipv6: BTreeMap<String, String>,
    pub dns: Vec<String>,
    pub domains: Vec<String>,
    pub proxy: Proxy,
    pub config: ConnectionConfig,
}
impl Service {
    pub fn display_name(&self) -> &str {
        if self.kind == "ethernet" && !self.interface.is_empty() {
            &self.interface
        } else {
            &self.name
        }
    }
}
/// Device modules publish data only. The desktop owns the GTK controls.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BluetoothControl {
    pub id: String,
    pub label: String,
    pub value: String,
    #[serde(default)]
    pub choices: Vec<String>,
    #[serde(default)]
    pub quick: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<crate::ControlStyle>,
}
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BluetoothPrompt {
    pub id: u64,
    pub device: String,
    pub message: String,
    pub input: bool,
    pub display: bool,
}
/// The `status` a transfer carries while the remote side has offered a file and
/// the user has not answered yet. The UI keys its accept button off this value,
/// so it is a contract between two processes rather than display text, and it is
/// spelled once: rewording it on either side would silently remove the button.
pub const TRANSFER_INCOMING: &str = crate::mark("Incoming");

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BluetoothTransfer {
    pub id: String,
    pub name: String,
    pub status: String,
    pub percent: Option<u8>,
}

/// Hardware detection is independent of BlueZ so the off switch remains reachable.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bluetooth {
    pub enabled: bool,
    pub blocked: bool,
    pub running: bool,
    pub prompt: Option<BluetoothPrompt>,
    pub receiving: bool,
    pub transfers: Vec<BluetoothTransfer>,
    pub pairing: Option<String>,
    pub available: bool,
    pub powered: bool,
    pub discovering: bool,
    pub devices: Vec<BluetoothDevice>,
}
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchAlerts {
    pub apps: Vec<String>,
    pub detail: u32,
}

/// Only these error codes cross the helper boundary. Never show raw device
/// output or stderr in the desktop session.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BluetoothControlError {
    MissingSdpTool,
    ServiceLookup,
    MissingChannel,
    MissingService,
    MissingCharacteristic,
    InputUnavailable,
    ResponseTimeout,
    IncompatibleResponse,
    Adapter,
    Socket,
    ChannelBusy,
    ChannelConnect,
    StatusTimeout,
    InvalidStatus,
    Unconfirmed,
}
impl std::fmt::Display for BluetoothControlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::MissingSdpTool => crate::mark("Bluetooth service lookup requires sdptool"),
            Self::ServiceLookup => crate::mark("Bluetooth service lookup failed"),
            Self::MissingChannel => crate::mark("Device did not advertise a control channel"),
            Self::MissingService => crate::mark("Required Bluetooth service unavailable"),
            Self::MissingCharacteristic => {
                crate::mark("Required Bluetooth characteristic unavailable")
            }
            Self::InputUnavailable => {
                crate::mark("Bluetooth input device is not ready or accessible")
            }
            Self::ResponseTimeout => crate::mark("Timed out waiting for the device to respond"),
            Self::IncompatibleResponse => {
                crate::mark("Unrecognized device response or unsupported firmware")
            }
            Self::Adapter => crate::mark("Bluetooth adapter unavailable for controls"),
            Self::Socket => crate::mark("Could not open a Bluetooth control socket"),
            Self::ChannelBusy => crate::mark("Device control channel is busy"),
            Self::ChannelConnect => crate::mark("Could not connect to the device control channel"),
            Self::StatusTimeout => crate::mark("Timed out waiting for earbud status"),
            Self::InvalidStatus => crate::mark("No valid earbud status received"),
            Self::Unconfirmed => crate::mark("Earbuds did not confirm the change"),
        })
    }
}
impl std::error::Error for BluetoothControlError {}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BluetoothDevice {
    pub preferences: crate::DevicePreferences,
    pub object_push: bool,
    pub busy: bool,
    pub module_error: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub module_error_reason: String,
    pub alerts: WatchAlerts,
    pub address: String,
    pub icon: String,
    pub module: String,
    pub controls: Vec<BluetoothControl>,
    pub path: String,
    pub name: String,
    pub alias: String,
    pub paired: bool,
    pub trusted: bool,
    pub connected: bool,
    pub rssi: Option<i16>,
    pub battery: Option<u8>,
}

/// ConnMan VPN service and its current tunnels.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Vpn {
    pub available: bool,
    #[serde(default)]
    pub activatable: bool,
    pub tunnels: Vec<VpnTunnel>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct VpnTunnel {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub host: String,
    pub state: String,
    pub interface: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct AuthRequest {
    pub id: u64,
    pub service: String,
    pub name: String,
    pub fields: Vec<AuthField>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct AuthField {
    pub name: String,
    pub secret: bool,
    pub required: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Audio {
    pub available: bool,
    pub outputs: Vec<AudioDevice>,
    pub inputs: Vec<AudioDevice>,
    pub streams: Vec<AudioStream>,
    pub cards: Vec<AudioCard>,
    pub default_output: String,
    pub default_input: String,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct AudioDevice {
    pub index: u32,
    pub name: String,
    pub description: String,
    pub volume: f64,
    pub muted: bool,
    pub balance: f64,
    pub port: String,
    pub ports: Vec<(String, String)>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct AudioStream {
    #[serde(default)]
    pub application: String,
    #[serde(default)]
    pub endpoint: u32,
    pub index: u32,
    pub name: String,
    pub input: bool,
    pub volume: f64,
    pub muted: bool,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct AudioCard {
    pub index: u32,
    pub description: String,
    pub profile: String,
    pub profiles: Vec<(String, String)>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Displays {
    pub available: bool,
    pub outputs: Vec<Output>,
    pub brightness: Vec<Brightness>,
    pub pending: Option<u64>,
    pub hdr_requested: bool,
    pub renderer: String,
    pub hdr_status: String,
    pub brightness_status: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub monitors: Vec<MonitorInfo>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Output {
    pub name: String,
    pub make: String,
    pub model: String,
    pub serial: String,
    pub enabled: bool,
    pub x: i32,
    pub y: i32,
    pub scale: f64,
    pub transform: u32,
    pub adaptive_sync: bool,
    #[serde(default)]
    pub hdr: bool,
    #[serde(default)]
    pub six_bpc: bool,
    pub adaptive_sync_control: bool,
    #[serde(default)]
    pub hdr_control: bool,
    #[serde(default)]
    pub six_bpc_control: bool,
    pub current: Option<Mode>,
    pub modes: Vec<Mode>,
    /// Parallel to modes. Empty for backends without per-mode scale information.
    /// Keep capabilities out of Mode, which is also sent in apply requests.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mode_scales: Vec<ModeScales>,
}
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModeScales {
    pub fixed: Vec<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variable: Vec<f64>,
}
impl Output {
    pub fn identity(&self) -> String {
        if self.serial.is_empty() {
            format!("{}|{}|{}", self.make, self.model, self.name)
        } else {
            format!("{}|{}|{}", self.make, self.model, self.serial)
        }
    }
    pub fn config(&self) -> OutputConfig {
        OutputConfig {
            name: self.name.clone(),
            enabled: self.enabled,
            mode: self.current.clone(),
            x: self.x,
            y: self.y,
            scale: self.scale,
            transform: self.transform,
            adaptive_sync: self.adaptive_sync,
            hdr: self.hdr,
            six_bpc: self.six_bpc,
        }
    }
}
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mode {
    pub width: i32,
    pub height: i32,
    pub refresh: i32,
    pub preferred: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputConfig {
    pub name: String,
    pub enabled: bool,
    pub mode: Option<Mode>,
    pub x: i32,
    pub y: i32,
    pub scale: f64,
    pub transform: u32,
    pub adaptive_sync: bool,
    #[serde(default)]
    pub hdr: bool,
    #[serde(default)]
    pub six_bpc: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Brightness {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub percent: f64,
    pub ddc: bool,
}

impl Brightness {
    pub fn short_label(&self) -> &str {
        self.model
            .as_deref()
            .filter(|model| !model.is_empty())
            .unwrap_or(&self.name)
    }

    pub fn label(&self) -> String {
        if self.short_label() == self.name {
            self.name.clone()
        } else {
            format!("{} ({})", self.short_label(), self.name)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub id: String,
    pub fingerprint: String,
    pub manufacturer: String,
    pub model: String,
    pub serial: String,
    pub device: String,
    pub connector: Option<String>,
    pub product: u16,
    pub mccs: String,
}

impl MonitorInfo {
    pub fn label(&self) -> String {
        let device = self.connector.as_deref().unwrap_or(&self.device);
        if self.model.is_empty() {
            device.into()
        } else {
            format!("{} ({device})", self.model)
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MonitorInventory {
    pub monitors: Vec<MonitorInfo>,
    pub brightness: Vec<Brightness>,
    pub status: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MonitorDetails {
    pub monitor: MonitorInfo,
    pub features: Vec<MonitorFeature>,
    pub capabilities: String,
    pub warning: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MonitorFeature {
    pub code: u8,
    pub name: String,
    pub description: String,
    pub readable: bool,
    pub writable: bool,
    pub advertised: bool,
    pub kind: MonitorFeatureKind,
    pub value: Option<u16>,
    pub maximum: Option<u16>,
    pub text: Option<String>,
    pub choices: Vec<(u16, String)>,
    pub available: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MonitorFeatureKind {
    Range,
    Choice,
    Action,
    Raw,
    Table,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MonitorProfile {
    pub version: u8,
    pub fingerprint: String,
    pub values: Vec<MonitorProfileValue>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MonitorProfileValue {
    pub code: u8,
    pub value: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MonitorProfileResult {
    pub applied: Vec<u8>,
    pub failure: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "kebab-case", deny_unknown_fields)]
pub enum MonitorRequest {
    Inventory {},
    Brightness { id: String, percent: f64 },
    Details { id: String },
    Read { id: String, code: u8 },
    Set { id: String, code: u8, value: u16 },
    Export { id: String },
    Restore { id: String, profile: MonitorProfile },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FontRenderingPreset {
    Natural,
    #[default]
    Balanced,
    Sharp,
}

fn normal_text_scale() -> f64 {
    1.0
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Appearance {
    #[serde(default)]
    pub font_rendering: FontRenderingPreset,
    #[serde(default = "normal_text_scale", skip_serializing_if = "is_normal_scale")]
    pub text_scale: f64,
    #[serde(default)]
    pub desktop: crate::desktop::Desktop,
    #[serde(default = "previews_enabled")]
    pub window_previews: bool,
    pub wallpapers: Vec<Wallpaper>,
    pub color: String,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub solid_backgrounds: std::collections::BTreeMap<String, String>,
    /// Effective session scheme in snapshots. Older on-disk values are migrated to GSettings.
    #[serde(default = "follow_desktop")]
    pub color_scheme: String,
}
impl Appearance {
    /// Resolve a display-specific choice before the shared background.
    pub fn background(&self, output: &str) -> (Option<&Wallpaper>, &str) {
        for target in [output, "*"] {
            if let Some(color) = self.solid_backgrounds.get(target) {
                return (None, color);
            }
            if let Some(wallpaper) = self.wallpapers.iter().rev().find(|w| w.output == target) {
                return (Some(wallpaper), &self.color);
            }
        }
        (None, &self.color)
    }
}

pub const DEFAULT_WALLPAPER: &str = "/usr/share/backgrounds/uflinux/Dark_Ivy.jpg";

impl Default for Appearance {
    fn default() -> Self {
        Self {
            desktop: Default::default(),
            font_rendering: FontRenderingPreset::default(),
            text_scale: normal_text_scale(),
            window_previews: true,
            wallpapers: vec![Wallpaper {
                output: "*".into(),
                file: DEFAULT_WALLPAPER.into(),
                fit: "fill".into(),
            }],
            color: "#102c46".into(),
            solid_backgrounds: Default::default(),
            color_scheme: "default".into(),
        }
    }
}
fn is_normal_scale(scale: &f64) -> bool {
    *scale == 1.0
}
fn follow_desktop() -> String {
    "default".into()
}
fn previews_enabled() -> bool {
    true
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wallpaper {
    pub output: String,
    pub file: String,
    pub fit: String,
}
/// User preferences for uflinux-screencapture. The capture tool reads this section
/// over D-Bus and never writes it, so the tool itself stays daemonless.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenCapture {
    pub image_format: CaptureFormat,
    /// Empty means "$XDG_PICTURES_DIR/Screenshots".
    pub screenshot_dir: String,
    pub copy_to_clipboard: bool,
    pub flash: bool,
    pub delay_seconds: u8,
    pub include_cursor: bool,
    pub target: CaptureTarget,
    pub advanced_view: bool,
    pub quality: CaptureQuality,
    /// Only used when quality is ConstantBitrate, mirroring the backend frontend.
    pub bitrate_kbps: u32,
    pub fps: u8,
    pub audio_source: AudioSource,
    /// None means "let the backend choose".
    pub video_codec: Option<String>,
    pub container: Option<String>,
    pub audio_codec: Option<AudioCodec>,
    pub framerate_mode: FramerateMode,
    pub color_range: ColorRange,
}

/// What the installed gpu-screen-recorder actually supports. The settings page
/// filters its option lists with this so a user cannot choose an unavailable codec.
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureCapabilities {
    /// None until the first probe finishes, or when reading an older snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend_installed: Option<bool>,
    /// The installed recorder successfully reported its capabilities.
    pub backend_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_vendor: Option<String>,
    pub image_formats: Vec<String>,
    pub video_codecs: Vec<String>,
    pub containers: Vec<String>,
}
impl CaptureCapabilities {
    /// True when the backend can write this image format (or is unknown, in which
    /// case the UI keeps every option available rather than hiding the default).
    pub fn supports_image(&self, id: &str) -> bool {
        !self.backend_available || self.image_formats.iter().any(|f| f == id)
    }
    /// Known codecs the backend reports it can encode, in the fixed display order.
    pub fn video_codec_list(&self) -> Vec<String> {
        if !self.backend_available {
            return Vec::new();
        }
        self.filter(&VIDEO_CODECS, &self.video_codecs)
            .into_iter()
            .filter(|codec| codec != "auto" && codec != "h264_software" && !codec.contains("_hdr"))
            .collect()
    }
    /// Known containers the backend reports it can write, in the fixed display order.
    pub fn container_list(&self) -> Vec<String> {
        self.filter(&CONTAINERS, &self.containers)
            .into_iter()
            .filter(|container| container != "mp3")
            .collect()
    }
    fn filter(&self, known: &[&str], reported: &[String]) -> Vec<String> {
        if !self.backend_available {
            return known.iter().map(|k| (*k).to_string()).collect();
        }
        known
            .iter()
            .filter(|k| reported.iter().any(|r| r == *k))
            .map(|k| (*k).to_string())
            .collect()
    }
}

impl Default for ScreenCapture {
    fn default() -> Self {
        Self {
            image_format: CaptureFormat::default(),
            screenshot_dir: String::new(),
            copy_to_clipboard: true,
            flash: true,
            delay_seconds: 0,
            include_cursor: true,
            target: CaptureTarget::default(),
            advanced_view: false,
            quality: CaptureQuality::default(),
            bitrate_kbps: DEFAULT_BITRATE_KBPS,
            fps: DEFAULT_FPS,
            audio_source: AudioSource::default(),
            video_codec: None,
            container: None,
            audio_codec: None,
            framerate_mode: FramerateMode::default(),
            color_range: ColorRange::default(),
        }
    }
}

pub const DEFAULT_FPS: u8 = 60;
pub const DEFAULT_BITRATE_KBPS: u32 = 15000;
pub const MAX_BITRATE_KBPS: u32 = 500_000;
pub const MAX_DELAY_SECONDS: u8 = 30;
pub const MAX_FPS: u8 = 240;

/// Video codec names accepted by the backend's -k option.
pub const VIDEO_CODECS: [&str; 19] = [
    "auto",
    "h264",
    "hevc",
    "av1",
    "vp8",
    "vp9",
    "hevc_hdr",
    "av1_hdr",
    "hevc_10bit",
    "av1_10bit",
    "h264_vulkan",
    "hevc_vulkan",
    "hevc_10bit_vulkan",
    "av1_vulkan",
    "av1_hdr_vulkan",
    "av1_10bit_vulkan",
    "h264_v4l2",
    "hevc_v4l2",
    "h264_software",
];

/// Container names accepted by the backend's -c option.
pub const CONTAINERS: [&str; 5] = ["mp4", "mkv", "flv", "webm", "mp3"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CaptureFormat {
    Png,
    Jpeg,
    #[default]
    Webp,
}
impl CaptureFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Png => ui_label("PNG"),
            Self::Jpeg => ui_label("JPEG"),
            Self::Webp => ui_label("WebP"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CaptureTarget {
    #[default]
    Screen,
    Window,
    Area,
}
impl CaptureTarget {
    pub fn label(self) -> &'static str {
        match self {
            Self::Screen => capture_label("Screen"),
            Self::Window => capture_label("Window"),
            Self::Area => capture_label("Area"),
        }
    }
}

/// Mirrors the quality presets of the backend's own GTK frontend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CaptureQuality {
    Medium,
    High,
    #[default]
    VeryHigh,
    Ultra,
    ConstantBitrate,
}
impl CaptureQuality {
    pub fn id(self) -> &'static str {
        match self {
            Self::Medium => "medium",
            Self::High => "high",
            Self::VeryHigh => "very_high",
            Self::Ultra => "ultra",
            Self::ConstantBitrate => "cbr",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Medium => ui_label("Medium"),
            Self::High => ui_label("High"),
            Self::VeryHigh => ui_label("Very high"),
            Self::Ultra => ui_label("Ultra"),
            Self::ConstantBitrate => ui_label("Constant bitrate"),
        }
    }
    pub fn hint(self) -> &'static str {
        match self {
            Self::VeryHigh => ui_label("Recommended for recording"),
            Self::ConstantBitrate => ui_label("Recommended for live streaming"),
            _ => "",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AudioSource {
    #[default]
    None,
    Output,
    Input,
    OutputAndInput,
}
impl AudioSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::None => capture_label("No audio"),
            Self::Output => capture_label("System output"),
            Self::Input => capture_label("Microphone"),
            Self::OutputAndInput => capture_label("System output and microphone"),
        }
    }
    /// The value for the backend's -a option, or None when nothing is captured.
    pub fn backend(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Output => Some("default_output"),
            Self::Input => Some("default_input"),
            Self::OutputAndInput => Some("default_output|default_input"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FramerateMode {
    #[default]
    Auto,
    Constant,
    Variable,
    Content,
}
impl FramerateMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => ui_label("Automatic"),
            Self::Constant => ui_label("Constant"),
            Self::Variable => ui_label("Variable"),
            Self::Content => ui_label("Sync to content"),
        }
    }
    /// The value for the backend's -fm option; Auto leaves the flag out entirely.
    pub fn backend(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Constant => Some("cfr"),
            Self::Variable => Some("vfr"),
            Self::Content => Some("content"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ColorRange {
    #[default]
    Limited,
    Full,
}
impl ColorRange {
    pub fn label(self) -> &'static str {
        match self {
            Self::Limited => ui_label("Limited"),
            Self::Full => ui_label("Full"),
        }
    }
    /// Limited is the backend default, so only Full produces a flag.
    pub fn backend(self) -> Option<&'static str> {
        match self {
            Self::Limited => None,
            Self::Full => Some("full"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AudioCodec {
    #[default]
    Opus,
    Aac,
}
impl AudioCodec {
    pub fn id(self) -> &'static str {
        match self {
            Self::Opus => "opus",
            Self::Aac => "aac",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Opus => "Opus",
            Self::Aac => "AAC",
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct DateTime {
    pub timezone: String,
    pub time_sync_enabled: bool,
    pub sntp_running: bool,
    pub synchronized: Option<bool>,
    pub timeservers: Vec<String>,
    pub utc_seconds: i64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionConfig {
    pub ipv4: BTreeMap<String, String>,
    pub ipv6: BTreeMap<String, String>,
    pub dns: Vec<String>,
    pub domains: Vec<String>,
    pub proxy: Proxy,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proxy {
    pub method: String,
    pub url: String,
    pub servers: Vec<String>,
    pub excludes: Vec<String>,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub destination: String,
    pub gateway: Option<String>,
    pub metric: u32,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enterprise {
    pub ssid: String,
    pub method: String,
    pub identity: String,
    pub anonymous_identity: String,
    pub password: String,
    pub server_domain: String,
    pub ca_pem: String,
    pub client_certificate_pem: String,
    pub private_key_pem: String,
    pub key_password: String,
}

/// uflinux-rds view. `installed` is false when the rds package is absent, so the
/// page explains itself instead of showing an empty Remote Desktop tab.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rdp {
    /// False while the broker is unreachable (package not installed).
    pub installed: bool,
    /// True when the service is running and in a runlevel.
    pub enabled: bool,
    pub rdp_port: u16,
    pub web_enabled: bool,
    pub web_port: u16,
    /// Only meaningful with the web client enabled.
    pub https: bool,
    pub certificate_mode: CertificateMode,
    /// Used when certificate_mode is Custom; None means "not chosen yet".
    pub custom_certificate_path: Option<String>,
    pub custom_key_path: Option<String>,
    pub max_sessions: u16,
    pub codecs: RdpCodecs,
    pub sessions: Vec<RdpSession>,
    #[serde(default)]
    pub moonlight: Moonlight,
    /// Last broker or helper failure, shown verbatim on the page.
    pub error: Option<String>,
}
impl Default for Rdp {
    fn default() -> Self {
        Self {
            installed: false,
            enabled: false,
            rdp_port: DEFAULT_RDP_PORT,
            web_enabled: false,
            web_port: DEFAULT_RDP_WEB_PORT,
            https: true,
            certificate_mode: CertificateMode::default(),
            custom_certificate_path: None,
            custom_key_path: None,
            max_sessions: DEFAULT_RDP_MAX_SESSIONS,
            codecs: RdpCodecs::default(),
            sessions: Vec::new(),
            moonlight: Moonlight::default(),
            error: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Moonlight {
    pub installed: bool,
    pub enabled: bool,
    pub listening: bool,
    pub starting: bool,
    pub error: Option<String>,
    pub pending: Vec<MoonlightPairRequest>,
    pub clients: Vec<MoonlightClient>,
    pub sessions: Vec<MoonlightSession>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoonlightPairRequest {
    pub pair_secret: String,
    pub client_ip: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoonlightClient {
    pub client_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoonlightSession {
    pub id: String,
    pub username: Option<String>,
    pub state: String,
}

pub const DEFAULT_RDP_PORT: u16 = 3389;
pub const DEFAULT_RDP_WEB_PORT: u16 = 3390;
pub const DEFAULT_RDP_MAX_SESSIONS: u16 = 4;
pub const MAX_RDP_SESSIONS: u16 = 64;

/// Where the TLS material for the web client comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CertificateMode {
    /// Generated in the gateway with rcgen.
    #[default]
    SelfSigned,
    /// User-supplied PEM pair.
    Custom,
}
impl CertificateMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::SelfSigned => ui_label("Self-signed"),
            Self::Custom => ui_label("Custom certificate"),
        }
    }
}

/// Codec policy for the whole host. The per-connection tier is decided by the
/// session binary from these preferences plus the client capabilities.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdpCodecs {
    pub allow_h264: bool,
    pub allow_remotefx: bool,
    pub hardware_acceleration: HardwareAccel,
    /// VA-API render node reported by the session probe; None means no device.
    pub detected_device: Option<String>,
}
impl Default for RdpCodecs {
    fn default() -> Self {
        Self {
            allow_h264: true,
            allow_remotefx: true,
            hardware_acceleration: HardwareAccel::default(),
            detected_device: None,
        }
    }
}

/// How hard the gateway should try to use a GPU encoder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HardwareAccel {
    /// Use VA-API when the probe finds a driver, otherwise drop a tier.
    #[default]
    Auto,
    /// Refuse to fall back to a software encoder.
    Always,
    /// Never touch the GPU, even when one is present.
    Off,
}
impl HardwareAccel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => ui_label("Automatic"),
            Self::Always => ui_label("Always use hardware"),
            Self::Off => ui_label("Software only"),
        }
    }
}

/// One live RDP connection, as reported by the broker roster.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdpSession {
    /// Opaque broker id, the value RdpDisconnect takes.
    pub id: String,
    pub username: String,
    pub client_address: String,
    pub connected_since_secs: u64,
    /// Encoder the session settled on, best-first.
    pub codec: CodecTier,
    /// Extra detail for the page, e.g. "VA-API: /dev/dri/renderD128 (Intel iHD)".
    pub codec_detail: Option<String>,
    /// True when the client came through the web gateway.
    pub web: bool,
}

/// The encoder tiers, best-first. QOI/QOIz is the fallback and the only choice
/// for a browser client.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CodecTier {
    /// EGFX AVC420/AVC444 through a VA-API device.
    H264Vaapi,
    /// EGFX AVC through the bundled OpenH264 loader.
    H264Software,
    RemoteFx,
    Qoi,
    QoiZ,
}
impl CodecTier {
    pub fn label(self) -> &'static str {
        match self {
            Self::H264Vaapi => ui_label("H.264 (hardware)"),
            Self::H264Software => ui_label("H.264 (software)"),
            Self::RemoteFx => ui_label("RemoteFX"),
            Self::Qoi => ui_label("QOI"),
            Self::QoiZ => ui_label("QOI+zstd"),
        }
    }
    pub fn is_h264(self) -> bool {
        matches!(self, Self::H264Vaapi | Self::H264Software)
    }
}

/// CUPS and SANE view. `installed` is false when the printing stack is absent,
/// so the page explains itself instead of showing an empty Printing tab.
///
/// The stack ships in the image but inert: with `enabled` false there is no
/// cupsd, no avahi-daemon and no listener at all, so the whole feature costs
/// nothing until the switch is flipped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Printing {
    /// False until the service has checked the installed printing stack.
    #[serde(default)]
    pub checked: bool,
    /// False when cupsd is missing from the image.
    pub installed: bool,
    /// True when cupsd is in the default runlevel, i.e. the toggle is on.
    pub enabled: bool,
    /// True while cupsd is actually running; a disabled queue set can be
    /// enabled but stopped, and the page then offers Start.
    pub running: bool,
    /// cupsd's share-printers state.
    pub shared: bool,
    /// mDNS/DNS-SD discovery state, i.e. whether avahi-daemon is up.
    pub discovery: bool,
    /// Configured queues, empty until a printer is added.
    pub queues: Vec<PrinterQueue>,
    /// Devices `lpinfo -v` reported without a queue of their own.
    pub devices: Vec<DiscoveredDevice>,
    pub scanners: Vec<ScannerDevice>,
    /// Queue CUPS marks as the system default, empty when none is set.
    pub default: String,
    /// Last helper or backend failure, shown verbatim on the page.
    pub error: Option<String>,
}
impl Default for Printing {
    fn default() -> Self {
        Self {
            checked: false,
            installed: false,
            enabled: false,
            running: false,
            shared: false,
            discovery: false,
            queues: Vec::new(),
            devices: Vec::new(),
            scanners: Vec::new(),
            default: String::new(),
            error: None,
        }
    }
}

/// One CUPS queue as `lpstat` reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrinterQueue {
    pub name: String,
    pub state: PrinterState,
    /// IPP device URI as configured.
    pub uri: String,
    /// Driver or make-and-model string; empty for a driverless IPP queue.
    pub driver: String,
    pub is_default: bool,
    /// False while the queue rejects new jobs.
    pub accepting: bool,
    /// Extra status text from lpstat, e.g. "disabled since ...".
    pub detail: String,
    /// How the queue is reached, so the page can group wired and network.
    pub kind: DeviceKind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PrinterState {
    Idle,
    Processing,
    /// Stopped by the user or by an error; it needs cupsenable.
    Stopped,
    #[default]
    Unknown,
}
impl PrinterState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => ui_label("Idle"),
            Self::Processing => ui_label("Printing"),
            Self::Stopped => ui_label("Stopped"),
            Self::Unknown => ui_label("Unknown"),
        }
    }
}

/// A device `lpinfo -v` found that has no queue yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredDevice {
    /// Full device URI, passed back unchanged when the queue is created.
    pub uri: String,
    pub kind: DeviceKind,
    pub description: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeviceKind {
    Usb,
    /// Reached over the network: ipp, ipps, https, http, socket, lpd, smb.
    Network,
    /// A `direct` backend entry, typically a locally attached vendor device.
    Direct,
    #[default]
    Other,
}
impl DeviceKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Usb => ui_label("USB"),
            Self::Network => ui_label("Network"),
            Self::Direct => ui_label("Local"),
            Self::Other => ui_label("Other"),
        }
    }

    /// Classifies a CUPS device URI by its scheme, the only signal that is
    /// always present and never wrong about the transport. Some backends
    /// advertise a scheme with no colon at all (`direct hp`), so the leading
    /// token is the scheme whether it is followed by `:` or by a space.
    pub fn from_uri(uri: &str) -> Self {
        let head = uri.split([':', ' ']).next().unwrap_or("");
        match head {
            "usb" | "hpusb" | "usbhp" => Self::Usb,
            "direct" => Self::Direct,
            // The HP backend serves both transports and says which one it used
            // in the path, and `beh` is a generic wrapper for anything.
            "hp" | "hpnp" => {
                if uri.contains("/net/") || uri.contains("?ip=") {
                    Self::Network
                } else {
                    Self::Usb
                }
            }
            "ipp" | "ipps" | "https" | "http" | "socket" | "lpd" | "smb" | "dnssd" | "ippusb" => {
                Self::Network
            }
            _ => Self::Other,
        }
    }
}

/// One scanner as `scanimage -L` reported it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScannerDevice {
    /// SANE backend name, e.g. "airscan:e0:EPSON XP-4100 Series".
    pub name: String,
    pub vendor: String,
    pub model: String,
    pub kind: ScannerKind,
}
impl ScannerDevice {
    /// What the page lists the device under.
    pub fn title(&self) -> String {
        match (self.vendor.is_empty(), self.model.is_empty()) {
            (true, true) => self.name.clone(),
            (true, false) => self.model.clone(),
            (false, true) => self.vendor.clone(),
            (false, false) => format!("{} {}", self.vendor, self.model),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScannerKind {
    Usb,
    /// Reached over the network, including eSCL and WSD scanners.
    Network,
    #[default]
    Other,
}
impl ScannerKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Usb => ui_label("USB"),
            Self::Network => ui_label("Network"),
            Self::Other => ui_label("Other"),
        }
    }

    /// Classifies a SANE device name by the backend that owns it, the only
    /// hint available without opening the device.
    pub fn from_backend(name: &str) -> Self {
        let Some((backend, _)) = name.split_once(':') else {
            return Self::Other;
        };
        match backend {
            "airscan" | "net" | "escl" | "http" | "wsd" | "epsonds" => Self::Network,
            _ => Self::Usb,
        }
    }
}

/// Splits a SANE device description such as `EPSON XP-4100 Scanner` into the
/// maker and the model, which is what a device list wants to show.
pub fn split_scanner_description(description: &str) -> (String, String) {
    let trimmed = description.trim();
    let trimmed = trimmed
        .strip_suffix("Scanner")
        .or_else(|| trimmed.strip_suffix("scanner"))
        .unwrap_or(trimmed)
        .trim_end();
    match trimmed.split_once(char::is_whitespace) {
        Some((vendor, model)) => (vendor.to_string(), model.trim().to_string()),
        // A one word description is a maker name far more often than a bare
        // model number, and the panel shows the two joined anyway.
        None => (trimmed.to_string(), String::new()),
    }
}

/// What the privileged helper reports back for one read-only status request.
/// The helper owns every CUPS and SANE parser, so the classification travels
/// with the data and the daemon only merges it into the panel state.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrintingObservation {
    #[serde(default)]
    pub queues: Vec<PrinterQueue>,
    #[serde(default)]
    pub devices: Vec<DiscoveredDevice>,
    #[serde(default)]
    pub scanners: Vec<ScannerDevice>,
    #[serde(default)]
    pub shared: bool,
    #[serde(default)]
    pub default: String,
    #[serde(default)]
    pub error: Option<String>,
}

/// The NVIDIA open-kernel-module driver view. UFLinux offers the driver as an
/// opt-in package, so `installed` is false on every machine until the user asks
/// for it, and `available` is false when there is no NVIDIA card the open
/// module could ever drive.
///
/// `open_compatible` is the answer to the question the page is really asking:
/// can this machine take the open module at all? It is false when any detected
/// card predates Turing, which is when the page recommends nouveau instead.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nvidia {
    /// False while no NVIDIA card is present, or the page cannot tell.
    pub available: bool,
    /// True while the driver package is installed.
    pub installed: bool,
    /// Version of the installed driver, e.g. `575.57.08`; None when not
    /// installed or not readable.
    pub driver_version: Option<String>,
    /// The kernel flavour the running kernel came from, e.g. `nvidia`. The
    /// driver only loads on the flavour that carries it, so a mismatch is what
    /// `reboot_required` reports after an install.
    pub kernel_flavour: Option<String>,
    /// The NVIDIA cards in the machine, empty when none was detected.
    pub gpus: Vec<NvidiaGpu>,
    /// False when at least one card must stay on nouveau.
    pub open_compatible: bool,
    /// True while nvidia.ko is loaded, i.e. the driver is actually in use.
    pub modules_loaded: bool,
    /// The installed package and the running kernel disagree.
    pub reboot_required: bool,
    /// Saved boot policy and whether a restart is needed to apply it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_unlock: Option<NvidiaUnlock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver_selection: Option<NvidiaDriverSelection>,
    /// Last helper or backend failure, shown verbatim on the page.
    pub error: Option<String>,
}
impl Default for Nvidia {
    fn default() -> Self {
        Self {
            available: false,
            installed: false,
            driver_version: None,
            kernel_flavour: None,
            gpus: Vec::new(),
            // Nothing detected means nothing is holding the driver back; see
            // nvidia::all_compatible.
            open_compatible: true,
            modules_loaded: false,
            reboot_required: false,
            gpu_unlock: None,
            driver_selection: None,
            error: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NvidiaDriver {
    Nouveau,
    Nvidia,
    Nvdriver,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NvidiaDriverSelection {
    pub selected: NvidiaDriver,
    pub running: Option<NvidiaDriver>,
    pub reboot_required: bool,
    pub nvdriver_compatible: bool,
    /// Unknown when the signed repository could not be contacted.
    pub nvdriver_available: Option<bool>,
    pub nvdriver_version: Option<String>,
}

/// One NVIDIA PCI function, as sysfs reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NvidiaGpu {
    /// The full PCI address, distinct even for cards with the same device ID.
    #[serde(default)]
    pub pci_address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlock: Option<NvidiaUnlockStatus>,
    /// The four-digit PCI device id, lowercase, e.g. `2204`.
    pub device_id: String,
    /// Human-readable card name when something could supply one.
    pub name: Option<String>,
    /// False for a pre-Turing card, which has to stay on nouveau.
    pub open_compatible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NvidiaUnlock {
    pub enabled: bool,
    pub reboot_required: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum NvidiaUnlockStatus {
    Working,
    Disabled,
    Error { reason: String },
}

/// Exhaustive actions, not an arbitrary D-Bus proxy or command runner.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Action {
    Haptics {
        request: crate::haptics::Command,
    },
    SetLocalization {
        preferences: uflinux_locale::Preferences,
    },
    Refresh {},
    SetIdle {
        policy: crate::power::IdlePolicy,
    },
    RefreshPage {
        page: String,
    },
    SetPowerProfile {
        profile: PowerProfile,
    },
    Networking {
        enabled: bool,
    },
    Wifi {
        enabled: bool,
    },
    Scan {},
    Connect {
        service: String,
    },
    Disconnect {
        service: String,
    },
    Forget {
        service: String,
    },
    ConnectHidden {
        ssid: String,
        passphrase: String,
    },
    AutoConnect {
        service: String,
        enabled: bool,
    },
    ConfigureConnection {
        service: String,
        config: ConnectionConfig,
    },
    AuthReply {
        id: u64,
        values: BTreeMap<String, String>,
    },
    AuthCancel {
        id: u64,
    },
    BluetoothPower {
        enabled: bool,
    },
    BluetoothScan {},
    BluetoothStopScan {},
    BluetoothCancelPair {},
    BluetoothReply {
        id: u64,
        answer: Option<String>,
    },
    BluetoothRename {
        device: String,
        alias: String,
    },
    BluetoothRefresh {
        device: String,
    },
    /// A visible quick panel requests one read. Only details supply a path.
    BluetoothPoll {
        device: Option<String>,
    },
    BluetoothActivity {
        device: String,
    },
    BluetoothUnlock {
        device: String,
        key: String,
        remember: bool,
    },
    BluetoothPreferences {
        device: String,
        preferences: crate::DevicePreferences,
    },
    BluetoothPreset {
        device: String,
        name: String,
    },
    BluetoothAlerts {
        device: String,
        alerts: WatchAlerts,
    },
    BluetoothControl {
        device: String,
        id: String,
        value: String,
    },
    BluetoothReceive {
        enabled: bool,
    },
    BluetoothSend {
        device: String,
        files: Vec<String>,
    },
    BluetoothTransfer {
        id: String,
        accept: bool,
    },
    BluetoothPair {
        device: String,
    },
    BluetoothUnpair {
        device: String,
    },
    BluetoothTrust {
        device: String,
        enabled: bool,
    },
    BluetoothConnect {
        device: String,
    },
    BluetoothDisconnect {
        device: String,
    },
    VpnActivate {},
    VpnConnect {
        tunnel: String,
    },
    VpnDisconnect {
        tunnel: String,
    },
    /// Creates a ConnMan WireGuard provider: keys are the WireGuard.* session
    /// properties (already parsed from a .conf by the UI); vpnd persists them.
    VpnImport {
        name: String,
        host: String,
        keys: BTreeMap<String, String>,
    },
    VpnRemove {
        tunnel: String,
    },
    SetVolume {
        input: bool,
        device: String,
        percent: f64,
    },
    SetMute {
        input: bool,
        device: String,
        muted: bool,
    },
    SetDefault {
        input: bool,
        device: String,
    },
    SetBalance {
        input: bool,
        device: String,
        balance: f64,
    },
    SetPort {
        input: bool,
        device: String,
        port: String,
    },
    SetProfile {
        card: u32,
        profile: String,
    },
    SetStream {
        input: bool,
        index: u32,
        percent: f64,
        muted: bool,
    },
    ApplyDisplays {
        outputs: Vec<OutputConfig>,
        hdr: bool,
    },
    ConfirmDisplays {
        id: u64,
    },
    RevertDisplays {},
    Brightness {
        id: String,
        percent: f64,
    },
    AdjustBrightness {
        delta: f64,
    },
    AdjustVolume {
        delta: f64,
    },
    ToggleMute {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        input: bool,
    },
    SetTextRendering {
        preset: FontRenderingPreset,
        scale: f64,
    },
    SetTheme {
        theme: crate::theme::Preferences,
    },
    SetAppearance {
        appearance: Appearance,
    },
    SetTiling {
        settings: WindowTiling,
    },
    ResetTiling {},
    SetPointing {
        kind: crate::pointing::Kind,
        setting: crate::pointing::Setting,
    },
    ResetPointing {
        kind: crate::pointing::Kind,
    },
    SetMouse {
        mouse: crate::pointing::MouseTarget,
        setting: crate::pointing::Setting,
    },
    ResetMouse {
        mouse: crate::pointing::MouseTarget,
    },
    SetScreenCapture {
        screen_capture: ScreenCapture,
    },
    ResetScreenCapture {},
    ScreenCaptureCapabilities {},
    /// Re-reads the broker state; the answer is the whole Rdp section.
    RdpStatus {},
    SetRdpPorts {
        rdp_port: u16,
        web_port: u16,
    },
    SetRdpWeb {
        enabled: bool,
        port: u16,
    },
    SetRdpHttps {
        enabled: bool,
    },
    SetRdpCertificate {
        mode: CertificateMode,
        certificate_path: Option<String>,
        key_path: Option<String>,
    },
    SetRdpCodecs {
        allow_h264: bool,
        allow_remotefx: bool,
        hardware_acceleration: HardwareAccel,
    },
    SetRdpMaxSessions {
        max_sessions: u16,
    },
    RdpDisconnect {
        session_id: String,
    },
    /// Privileged rds operations, forwarded to the rds package's own helper on
    /// org.uflinux.Rds.System1 rather than to the Settings system service.
    RdpSystem {
        operation: RdpSystemAction,
    },
    /// Re-reads cupsd and SANE; the answer is the whole Printing section.
    PrintingStatus {},
    /// Privileged printing operations, forwarded to the Settings system service.
    PrintingSystem {
        operation: PrintingSystemAction,
    },
    /// Re-reads the driver package, sysfs and the loaded modules; the answer is
    /// the whole Nvidia section.
    NvidiaStatus {},
    /// Privileged NVIDIA driver operations, forwarded to the Settings system
    /// service, which is the only process allowed to run apk.
    NvidiaSystem {
        operation: NvidiaSystemAction,
    },
    System {
        operation: SystemAction,
    },
}
/// What the privileged printing helper is allowed to do. Exhaustive for the
/// same reason as SystemAction: the helper never runs an arbitrary command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "kebab-case", deny_unknown_fields)]
pub enum PrintingSystemAction {
    /// Gathers queues, devices and scanners as root. Read-only, so it needs no
    /// polkit action: cupsd's own policy refuses `lpinfo -v` to a plain user and
    /// `/etc/cups/*.conf` is 0640 root:lp, so only the helper can look.
    Status {},
    /// Writes the policy file, rc-update add + rc-service start.
    Enable {},
    /// rc-service stop + rc-update del.
    Disable {},
    Start {},
    Stop {},
    /// cupsctl --share-printers / --no-share-printers.
    SetShared {
        shared: bool,
    },
    AddPrinter {
        name: String,
        uri: String,
        /// Empty asks CUPS for a driverless/IPP Everywhere queue.
        driver: String,
    },
    RemovePrinter {
        name: String,
    },
    SetDefaultPrinter {
        name: String,
    },
    SetPrinterEnabled {
        name: String,
        enabled: bool,
    },
    TestPage {
        name: String,
        /// The job title the print queue shows. The helper has no catalog of its
        /// own, so the window that asks for the page sends the wording it shows,
        /// and a window too old to have one sends no field at all. Left out rather
        /// than written as null, so an action that carries nothing extra is the
        /// same bytes as one that carries nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
}
/// What the in-package uflinux-rds-system helper is allowed to do over its own
/// bus name. Exhaustive for the same reason as SystemAction.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "kebab-case", deny_unknown_fields)]
pub enum RdpSystemAction {
    /// rc-update add + rc-service start.
    Enable {},
    /// rc-service stop + rc-update del.
    Disable {},
    Start {},
    Stop {},
    /// Installs the configured certificate/key and restarts the gateway.
    ApplyCertificate {},
    MoonlightEnable {
        enabled: bool,
    },
    MoonlightPin {},
    MoonlightRefresh {},
    MoonlightPair {
        request: String,
        pin: String,
    },
    MoonlightRevoke {
        client: String,
    },
    MoonlightDisconnect {
        session: String,
    },
}
/// What the NVIDIA driver page is allowed to ask the system helper to do.
/// Exhaustive for the same reason as SystemAction: the helper never runs an
/// arbitrary command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "kebab-case", deny_unknown_fields)]
pub enum NvidiaSystemAction {
    SelectDriver {
        driver: NvidiaDriver,
    },
    SetGpuUnlock {
        enabled: bool,
    },
    /// Re-reads the package database, sysfs and the loaded modules; read-only,
    /// so it needs no polkit action.
    Status {},
    /// `apk add` of the driver package, which pulls in the kernel flavour that
    /// carries the open modules.
    Install {},
    /// `apk del` of the driver package, which leaves the stock kernel behind.
    Remove {},
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "kebab-case", deny_unknown_fields)]
pub enum SystemAction {
    Bluetooth {
        enabled: bool,
    },
    Status {},
    PowerStatus {},
    PowerLimits {
        request: crate::power_limits::Request,
    },
    SetPowerProfile {
        profile: PowerProfile,
    },
    SetPowerButtons {
        on_ac: PowerButtonAction,
        on_battery: PowerButtonAction,
    },
    SetLoginTheme {
        theme: crate::theme::Login,
    },
    SetLoginPrivacy {
        hide: bool,
    },
    BootStatus {},
    SetMitigations {
        enabled: bool,
    },
    /// Shows or hides the boot menu. The boot entries are rewritten at once, so
    /// the change is visible on the next restart rather than at once.
    SetBootMenu {
        visible: bool,
    },
    SetTimezone {
        timezone: String,
    },
    SetTime {
        utc_seconds: i64,
    },
    SetTimeSync {
        enabled: bool,
    },
    Monitor {
        monitor: MonitorRequest,
    },
    DdcDiscover {},
    DdcBrightness {
        id: String,
        percent: f64,
    },
    GetRoutes {
        service: String,
    },
    SetRoutes {
        service: String,
        routes: Vec<Route>,
    },
    /// Printing and scanning administration. Its own variant so that the
    /// polkit action, not the datetime fallback, decides who may run it. The
    /// payload is called `printing` because `operation` is this enum's tag.
    Printing {
        printing: PrintingSystemAction,
    },
    /// NVIDIA driver installation and removal. Its own variant so that the
    /// polkit action, not the datetime fallback, decides who may run it. The
    /// payload is called `nvidia` because `operation` is this enum's tag.
    Nvidia {
        nvidia: NvidiaSystemAction,
    },
    Enterprise {
        profile: Enterprise,
    },
    HiddenProfile {
        ssid: String,
        passphrase: String,
    },
    ForgetCredentials {
        ssid: String,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PowerProfile {
    Performance,
    #[default]
    Balanced,
    PowerSaver,
}
impl PowerProfile {
    pub fn name(self) -> &'static str {
        match self {
            Self::Performance => "performance",
            Self::Balanced => "balanced",
            Self::PowerSaver => "power-saver",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Performance => "Performance",
            Self::Balanced => "Balanced",
            Self::PowerSaver => "Power saver",
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            Self::Performance => "PRF",
            Self::Balanced => "BAL",
            Self::PowerSaver => "SAV",
        }
    }
    pub fn parse(s: &str) -> crate::Result<Self> {
        match s {
            "performance" => Ok(Self::Performance),
            "balanced" => Ok(Self::Balanced),
            "power-saver" => Ok(Self::PowerSaver),
            _ => Err(crate::mark("Choose power-saver, balanced or performance").into()),
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PowerButtonAction {
    #[default]
    Poweroff,
    Suspend,
    Nothing,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowerPolicy {
    pub profile: PowerProfile,
    pub on_ac: PowerButtonAction,
    pub on_battery: PowerButtonAction,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Power {
    pub available: bool,
    pub profile: Option<PowerProfile>,
    pub policy: PowerPolicy,
    pub on_battery: bool,
    pub button_handler_running: bool,
    pub can_suspend: bool,
    #[serde(default)]
    pub batteries: Vec<Battery>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Battery {
    pub name: String,
    pub percent: Option<u8>,
    pub status: String,
    pub energy_full: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mitigations {
    /// `mitigations=off`: full speed, no runtime workaround for CPU bugs.
    #[default]
    Off,
    /// `mitigations=auto`: the kernel decides, at the cost of some performance.
    Auto,
}
impl Mitigations {
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Auto => "auto",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Disabled",
            Self::Auto => "Enabled",
        }
    }
    pub fn parse(s: &str) -> crate::Result<Self> {
        match s.trim() {
            "off" => Ok(Self::Off),
            "auto" => Ok(Self::Auto),
            _ => Err(crate::mark("Choose mitigations off or auto").into()),
        }
    }
}

/// Whether the boot entries are drawn at all. An installed machine hides them,
/// which is what lets the firmware's own picture survive until the startup
/// animation takes the display over; the installation media shows them, because
/// a machine that has not been installed yet is the one worth choosing an entry
/// on. The generator treats anything but `hidden` as a menu, so a hand-edited
/// policy cannot hide the recovery entries by accident.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BootMenu {
    /// The entries are listed and the default one boots after five seconds.
    #[default]
    Menu,
    /// `set uflinux_menu=0`: the default entry boots without a screen change.
    Hidden,
}
impl BootMenu {
    pub fn name(self) -> &'static str {
        match self {
            Self::Menu => "menu",
            Self::Hidden => "hidden",
        }
    }
    /// What the boot-menu row calls the two states. The page translates this with
    /// `tr(state.boot.configured.label())`, and a `match` arm is invisible to
    /// `xgettext`, so the two words carry the crate's no-op marker.
    pub fn label(self) -> &'static str {
        match self {
            Self::Menu => crate::mark("Shown"),
            Self::Hidden => crate::mark("Hidden"),
        }
    }
    /// The digit the generated configuration records this state as.
    pub fn digit(self) -> &'static str {
        match self {
            Self::Menu => "1",
            Self::Hidden => "0",
        }
    }
    pub fn from_digit(digit: &str) -> crate::Result<Self> {
        match digit.trim() {
            "1" => Ok(Self::Menu),
            "0" => Ok(Self::Hidden),
            _ => Err(crate::mark("Choose boot-menu show or hide").into()),
        }
    }
    pub fn from_visible(visible: bool) -> Self {
        if visible { Self::Menu } else { Self::Hidden }
    }
    pub fn parse(s: &str) -> crate::Result<Self> {
        match s.trim() {
            "menu" => Ok(Self::Menu),
            "hidden" => Ok(Self::Hidden),
            _ => Err(crate::mark("Choose boot_menu menu or hidden").into()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BootPolicy {
    pub mitigations: Mitigations,
    pub boot_menu: BootMenu,
}

/// What the system was configured to do, and what the running kernel was
/// actually started with. `applied` is read from the live command line rather
/// than from the boot entries, so it is `None` on a kernel booted without the
/// token; `reboot_required` is what says the recorded policy and the running
/// kernel disagree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Boot {
    pub available: bool,
    pub configured: Mitigations,
    pub applied: Option<Mitigations>,
    pub reboot_required: bool,
    #[serde(default)]
    pub reason: String,
    /// The menu half of the same record, reported apart because its availability
    /// is narrower: only a GRUB configuration has a menu to show.
    #[serde(default)]
    pub menu: BootMenuState,
}
impl Default for Boot {
    fn default() -> Self {
        Self {
            available: false,
            configured: Mitigations::Off,
            applied: None,
            reboot_required: false,
            reason: crate::mark("Boot configuration has not been read yet").into(),
            menu: BootMenuState::default(),
        }
    }
}

/// What the boot menu was configured to do. There is no running-kernel state to
/// compare it against, since the entries are the whole story: the helper writes
/// them and reads them back, so what is recorded is what the next restart does.
/// The entries of a device image are an extlinux menu or a bare command line,
/// which have no menu to hide, so those machines report the switch unavailable
/// rather than accepting a change nothing will act on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootMenuState {
    pub available: bool,
    pub configured: BootMenu,
    #[serde(default)]
    pub reason: String,
}
impl Default for BootMenuState {
    fn default() -> Self {
        Self {
            available: false,
            configured: BootMenu::Menu,
            reason: crate::mark("Boot configuration has not been read yet").into(),
        }
    }
}

#[cfg(test)]
mod rdp_tests {
    use super::*;

    #[test]
    fn rdp_section_defaults_to_a_disabled_host() {
        let rdp = Rdp::default();
        assert!(!rdp.installed);
        assert!(!rdp.enabled);
        assert_eq!(rdp.rdp_port, 3389);
        assert_eq!(rdp.web_port, 3390);
        assert!(!rdp.web_enabled);
        assert!(rdp.https);
        assert_eq!(rdp.certificate_mode, CertificateMode::SelfSigned);
        assert_eq!(rdp.custom_certificate_path, None);
        assert_eq!(rdp.custom_key_path, None);
        assert_eq!(rdp.max_sessions, 4);
        assert!(rdp.codecs.allow_h264);
        assert!(rdp.codecs.allow_remotefx);
        assert_eq!(rdp.codecs.hardware_acceleration, HardwareAccel::Auto);
        assert_eq!(rdp.codecs.detected_device, None);
        assert!(rdp.sessions.is_empty());
        assert_eq!(rdp.error, None);
    }

    #[test]
    fn snapshots_without_rdp_still_parse() {
        let mut value = serde_json::to_value(Snapshot::default()).unwrap();
        value.as_object_mut().unwrap().remove("rdp");
        let snapshot: Snapshot = serde_json::from_value(value).unwrap();
        assert_eq!(snapshot.rdp, Rdp::default());
    }

    #[test]
    fn rdp_actions_round_trip_with_kebab_case_tags() {
        for (json, action) in [
            (r#"{"action":"rdp-status"}"#, Action::RdpStatus {}),
            (
                r#"{"action":"set-rdp-ports","rdp_port":3391,"web_port":3392}"#,
                Action::SetRdpPorts {
                    rdp_port: 3391,
                    web_port: 3392,
                },
            ),
            (
                r#"{"action":"set-rdp-web","enabled":true,"port":3390}"#,
                Action::SetRdpWeb {
                    enabled: true,
                    port: 3390,
                },
            ),
            (
                r#"{"action":"set-rdp-https","enabled":false}"#,
                Action::SetRdpHttps { enabled: false },
            ),
            (
                r#"{"action":"set-rdp-certificate","mode":"custom","certificate_path":"/etc/uflinux/rds/server.pem","key_path":"/etc/uflinux/rds/server.key"}"#,
                Action::SetRdpCertificate {
                    mode: CertificateMode::Custom,
                    certificate_path: Some("/etc/uflinux/rds/server.pem".into()),
                    key_path: Some("/etc/uflinux/rds/server.key".into()),
                },
            ),
            (
                r#"{"action":"set-rdp-certificate","mode":"self-signed","certificate_path":null,"key_path":null}"#,
                Action::SetRdpCertificate {
                    mode: CertificateMode::SelfSigned,
                    certificate_path: None,
                    key_path: None,
                },
            ),
            (
                r#"{"action":"set-rdp-codecs","allow_h264":true,"allow_remotefx":false,"hardware_acceleration":"off"}"#,
                Action::SetRdpCodecs {
                    allow_h264: true,
                    allow_remotefx: false,
                    hardware_acceleration: HardwareAccel::Off,
                },
            ),
            (
                r#"{"action":"set-rdp-max-sessions","max_sessions":8}"#,
                Action::SetRdpMaxSessions { max_sessions: 8 },
            ),
            (
                r#"{"action":"rdp-disconnect","session_id":"42"}"#,
                Action::RdpDisconnect {
                    session_id: "42".into(),
                },
            ),
            (
                r#"{"action":"rdp-system","operation":{"operation":"apply-certificate"}}"#,
                Action::RdpSystem {
                    operation: RdpSystemAction::ApplyCertificate {},
                },
            ),
            (
                r#"{"action":"rdp-system","operation":{"operation":"enable"}}"#,
                Action::RdpSystem {
                    operation: RdpSystemAction::Enable {},
                },
            ),
        ] {
            let parsed: Action = serde_json::from_str(json).unwrap();
            assert_eq!(serde_json::to_string(&parsed).unwrap(), json);
            assert_eq!(serde_json::to_string(&action).unwrap(), json);
        }
    }

    #[test]
    fn printing_actions_round_trip_with_kebab_case_tags() {
        for (json, action) in [
            (r#"{"action":"printing-status"}"#, Action::PrintingStatus {}),
            (
                r#"{"action":"printing-system","operation":{"operation":"enable"}}"#,
                Action::PrintingSystem {
                    operation: PrintingSystemAction::Enable {},
                },
            ),
            (
                r#"{"action":"printing-system","operation":{"operation":"disable"}}"#,
                Action::PrintingSystem {
                    operation: PrintingSystemAction::Disable {},
                },
            ),
            (
                r#"{"action":"printing-system","operation":{"operation":"set-shared","shared":true}}"#,
                Action::PrintingSystem {
                    operation: PrintingSystemAction::SetShared { shared: true },
                },
            ),
            (
                r#"{"action":"printing-system","operation":{"operation":"add-printer","name":"Office","uri":"ipp://192.0.2.10/ipp/print","driver":""}}"#,
                Action::PrintingSystem {
                    operation: PrintingSystemAction::AddPrinter {
                        name: "Office".into(),
                        uri: "ipp://192.0.2.10/ipp/print".into(),
                        driver: String::new(),
                    },
                },
            ),
            (
                r#"{"action":"printing-system","operation":{"operation":"remove-printer","name":"Office"}}"#,
                Action::PrintingSystem {
                    operation: PrintingSystemAction::RemovePrinter {
                        name: "Office".into(),
                    },
                },
            ),
            (
                r#"{"action":"printing-system","operation":{"operation":"set-default-printer","name":""}}"#,
                Action::PrintingSystem {
                    operation: PrintingSystemAction::SetDefaultPrinter {
                        name: String::new(),
                    },
                },
            ),
            (
                r#"{"action":"printing-system","operation":{"operation":"set-printer-enabled","name":"Office","enabled":false}}"#,
                Action::PrintingSystem {
                    operation: PrintingSystemAction::SetPrinterEnabled {
                        name: "Office".into(),
                        enabled: false,
                    },
                },
            ),
            (
                r#"{"action":"printing-system","operation":{"operation":"test-page","name":"Office"}}"#,
                Action::PrintingSystem {
                    operation: PrintingSystemAction::TestPage {
                        name: "Office".into(),
                        title: None,
                    },
                },
            ),
            (
                r#"{"action":"system","operation":{"operation":"printing","printing":{"operation":"status"}}}"#,
                Action::System {
                    operation: SystemAction::Printing {
                        printing: PrintingSystemAction::Status {},
                    },
                },
            ),
        ] {
            let parsed: Action = serde_json::from_str(json).unwrap();
            assert_eq!(serde_json::to_string(&parsed).unwrap(), json);
            assert_eq!(serde_json::to_string(&action).unwrap(), json);
        }
    }

    #[test]
    fn unknown_printing_operations_are_rejected() {
        assert!(
            serde_json::from_str::<Action>(r#"{"action":"printing-system","operation":"enable"}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<Action>(
                r#"{"action":"printing-system","operation":{"operation":"run","command":"id"}}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<PrintingSystemAction>(
                r#"{"operation":"add-printer","name":"Office","uri":"ipp://h/p"}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<SystemAction>(
                r#"{"operation":"printing","printing":{"operation":"reboot"}}"#
            )
            .is_err()
        );
    }

    /// serde ignores `deny_unknown_fields` on an internally tagged variant that
    /// has no fields at all, so every no-payload verb is an empty struct
    /// variant. Without that, the daemon would accept a verb carrying junk and
    /// hand it to the helper instead of answering Invalid.
    #[test]
    fn verbs_without_a_payload_reject_extra_fields() {
        for json in [
            r#"{"action":"printing-system","operation":{"operation":"status","extra":true}}"#,
            r#"{"action":"printing-status","extra":true}"#,
            r#"{"action":"refresh","extra":true}"#,
            r#"{"action":"system","operation":{"operation":"status","extra":true}}"#,
            r#"{"action":"rdp-system","operation":{"operation":"apply-certificate","extra":true}}"#,
        ] {
            assert!(
                serde_json::from_str::<Action>(json).is_err(),
                "{json} was accepted"
            );
        }
        for json in [
            r#"{"operation":"status","extra":true}"#,
            r#"{"operation":"start","extra":true}"#,
        ] {
            assert!(
                serde_json::from_str::<PrintingSystemAction>(json).is_err(),
                "{json} was accepted"
            );
        }
    }

    #[test]
    fn snapshots_without_printing_still_parse() {
        let mut value = serde_json::to_value(Snapshot::default()).unwrap();
        value.as_object_mut().unwrap().remove("printing");
        let snapshot: Snapshot = serde_json::from_value(value).unwrap();
        assert_eq!(snapshot.printing, Printing::default());
    }

    #[test]
    fn device_transports_are_recognised_from_an_address() {
        assert_eq!(DeviceKind::from_uri("usb:/dev/usb/lp0"), DeviceKind::Usb);
        assert_eq!(
            DeviceKind::from_uri("hp:/net/OfficeJet?ip=192.0.2.5"),
            DeviceKind::Network
        );
        assert_eq!(DeviceKind::from_uri("hp:/usb/OfficeJet"), DeviceKind::Usb);
        assert_eq!(
            DeviceKind::from_uri("ipp://192.0.2.5/ipp/print"),
            DeviceKind::Network
        );
        assert_eq!(DeviceKind::from_uri("dnssd://x"), DeviceKind::Network);
        assert_eq!(DeviceKind::from_uri("direct hp"), DeviceKind::Direct);
        assert_eq!(DeviceKind::from_uri("beh"), DeviceKind::Other);
        assert_eq!(
            ScannerKind::from_backend("airscan:e0:EPSON"),
            ScannerKind::Network
        );
        assert_eq!(
            ScannerKind::from_backend("epson2:libusb:001:003"),
            ScannerKind::Usb
        );
    }

    #[test]
    fn scanner_descriptions_split_into_vendor_and_model() {
        assert_eq!(
            split_scanner_description("EPSON WorkForce Pro WF-4820 Scanner"),
            ("EPSON".to_string(), "WorkForce Pro WF-4820".to_string())
        );
        assert_eq!(
            split_scanner_description("Canon"),
            ("Canon".to_string(), String::new())
        );
        assert_eq!(
            split_scanner_description("  "),
            (String::new(), String::new())
        );
    }

    #[test]
    fn unknown_rdp_actions_and_operations_are_rejected() {
        assert!(serde_json::from_str::<Action>(r#"{"action":"rdp-run","command":"id"}"#).is_err());
        assert!(
            serde_json::from_str::<Action>(r#"{"action":"set-rdp-ports","rdp_port":3391}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<Action>(
                r#"{"action":"rdp-system","operation":"apply-certificate","command":"id"}"#
            )
            .is_err()
        );
        assert!(serde_json::from_str::<RdpSystemAction>(r#"{"operation":"reboot"}"#).is_err());
    }

    #[test]
    fn codec_tiers_report_their_family() {
        assert!(CodecTier::H264Vaapi.is_h264());
        assert!(CodecTier::H264Software.is_h264());
        assert!(!CodecTier::RemoteFx.is_h264());
        assert!(!CodecTier::Qoi.is_h264());
        assert!(!CodecTier::QoiZ.is_h264());
        assert_eq!(
            serde_json::to_string(&vec![
                CodecTier::H264Vaapi,
                CodecTier::H264Software,
                CodecTier::RemoteFx,
                CodecTier::Qoi,
                CodecTier::QoiZ,
            ])
            .unwrap(),
            r#"["h264-vaapi","h264-software","remote-fx","qoi","qoi-z"]"#
        );
    }
}

#[cfg(test)]
mod nvidia_tests {
    use super::*;

    #[test]
    fn nvidia_section_defaults_to_no_driver_and_no_card() {
        let nvidia = Nvidia::default();
        assert!(!nvidia.available);
        assert!(!nvidia.installed);
        assert_eq!(nvidia.driver_version, None);
        assert_eq!(nvidia.kernel_flavour, None);
        assert!(nvidia.gpus.is_empty());
        assert!(nvidia.open_compatible);
        assert!(!nvidia.modules_loaded);
        assert!(!nvidia.reboot_required);
        assert_eq!(nvidia.error, None);
    }

    #[test]
    fn snapshots_without_nvidia_still_parse() {
        let mut value = serde_json::to_value(Snapshot::default()).unwrap();
        value.as_object_mut().unwrap().remove("nvidia");
        let snapshot: Snapshot = serde_json::from_value(value).unwrap();
        assert_eq!(snapshot.nvidia, Nvidia::default());
    }

    #[test]
    fn nvidia_system_actions_round_trip_with_kebab_case_tags() {
        for (operation, nested) in [
            (
                NvidiaSystemAction::Status {},
                r#"{"operation":"nvidia","nvidia":{"operation":"status"}}"#,
            ),
            (
                NvidiaSystemAction::Install {},
                r#"{"operation":"nvidia","nvidia":{"operation":"install"}}"#,
            ),
            (
                NvidiaSystemAction::Remove {},
                r#"{"operation":"nvidia","nvidia":{"operation":"remove"}}"#,
            ),
            (
                NvidiaSystemAction::SetGpuUnlock { enabled: true },
                r#"{"operation":"nvidia","nvidia":{"operation":"set-gpu-unlock","enabled":true}}"#,
            ),
        ] {
            assert_eq!(
                serde_json::to_string(&SystemAction::Nvidia {
                    nvidia: operation.clone()
                })
                .unwrap(),
                nested
            );
            // SystemAction has no PartialEq, so compare it through its encoding.
            let parsed = serde_json::from_str::<SystemAction>(nested).unwrap();
            assert_eq!(serde_json::to_string(&parsed).unwrap(), nested);
        }
    }

    #[test]
    fn unknown_nvidia_operations_are_rejected() {
        assert!(serde_json::from_str::<NvidiaSystemAction>(r#"{"operation":"reboot"}"#).is_err());
        assert!(
            serde_json::from_str::<NvidiaSystemAction>(
                r#"{"operation":"install","command":"rm -rf /"}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<SystemAction>(
                r#"{"operation":"nvidia","nvidia":{"operation":"install","command":"id"}}"#
            )
            .is_err()
        );
        // The payload key is `nvidia`; `operation` is the enum's own tag.
        assert!(
            serde_json::from_str::<SystemAction>(
                r#"{"operation":"nvidia","action":{"operation":"install"}}"#
            )
            .is_err()
        );
    }

    #[test]
    fn a_detected_card_serialises_its_compatibility() {
        let nvidia = Nvidia {
            available: true,
            installed: true,
            driver_version: Some("575.57.08".into()),
            kernel_flavour: Some("nvidia".into()),
            gpus: vec![
                NvidiaGpu {
                    pci_address: String::new(),
                    unlock: None,
                    device_id: "1b00".into(),
                    name: None,
                    open_compatible: false,
                },
                NvidiaGpu {
                    pci_address: String::new(),
                    unlock: None,
                    device_id: "2204".into(),
                    name: Some("NVIDIA GeForce RTX 3080".into()),
                    open_compatible: true,
                },
            ],
            open_compatible: false,
            modules_loaded: false,
            reboot_required: true,
            gpu_unlock: None,
            driver_selection: None,
            error: None,
        };
        let json = serde_json::to_string(&nvidia).unwrap();
        assert!(json.contains(r#""device_id":"1b00""#));
        assert!(json.contains(r#""open_compatible":false"#));
        assert_eq!(serde_json::from_str::<Nvidia>(&json).unwrap(), nvidia);
    }
}

// Shared labels stay in English over D-Bus. Translate in each frontend.
const fn ui_label(text: &str) -> &str {
    text
}

const fn capture_label(text: &str) -> &str {
    text
}
