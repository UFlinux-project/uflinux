mod audio;
mod bluetooth;
mod capture;
pub mod compositor;
mod devices;
mod display;
use settings_core::connman as network;
mod nvidia;
mod printing;
mod rdp;
mod session;
use settings_core::vpn;

pub use session::{Session, run_headless};

pub enum HotkeyFeedback {
    Volume {
        percent: f64,
        muted: bool,
    },
    Microphone {
        muted: bool,
    },
    Brightness {
        percent: f64,
        connector: Option<String>,
        /// The monitor's name, or `None` for the built-in backlight.
        display: Option<String>,
    },
}

pub enum DesktopEvent {
    Hotkey(HotkeyFeedback),
    Locked,
}

/// Flags a message the service returns to the interface, which translates it when it shows
/// it; the daemon itself only ships the English text. Extraction only, it returns its argument.
pub const fn mark(text: &str) -> &str {
    text
}
