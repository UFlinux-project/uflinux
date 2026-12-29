//! Shared wire types and validation. This crate deliberately has no GTK dependency.
pub mod bluetooth;
pub use bluetooth::*;
pub mod boot;
pub mod bus;
pub mod clock;
pub mod connman;
pub mod desktop;
pub mod files;
pub mod graphics;
pub mod greeter;
pub mod haptics;
pub mod image;
pub mod layout;
pub mod memory;
pub mod model;
pub mod network;
pub mod nvidia;
pub mod panel;
pub mod pointing;
pub mod power;
pub mod power_limits;
pub mod theme;
pub mod tiling;
pub mod users;
pub mod validate;
pub mod vpn;
pub mod zones;

pub use model::*;
pub type Result<T> = std::result::Result<T, String>;
pub const SESSION_NAME: &str = "org.uflinux.Settings1";
pub const SESSION_PATH: &str = "/org/uflinux/Settings";
pub const SYSTEM_NAME: &str = "org.uflinux.Settings.System1";
pub const SYSTEM_PATH: &str = "/org/uflinux/Settings/System";
pub const MAX_REQUEST: usize = 256 * 1024;

/// Flags a message this crate returns to whoever shows it, which translates it when it draws
/// it; the crate itself only ships the English text. Extraction only, it returns its argument.
pub const fn mark(text: &str) -> &str {
    text
}

pub use uflinux_ai_client as ai;
pub mod assistant;
