//! Standalone Settings window and the shared Quick Settings panels.
#[path = "../../shared/ai_wizard.rs"]
mod ai_wizard;
#[path = "../../shared/app.rs"]
pub mod app;
#[path = "../../shared/append.rs"]
mod append;
#[path = "../../shared/auth.rs"]
mod auth;
mod chat;
#[path = "../../shared/gallery.rs"]
mod gallery;
#[path = "../../shared/locale_ui.rs"]
mod locale_ui;
mod menu_icons;
#[path = "../../shared/metrics.rs"]
mod metrics;
#[path = "../../shared/pages/mod.rs"]
mod pages;
#[path = "../../shared/popup.rs"]
mod popup;
mod search;
#[path = "../../shared/timezone_ui.rs"]
mod timezone_ui;
mod widgets;

fn main() {
    gettextrs::setlocale(gettextrs::LocaleCategory::LcAll, "");
    for domain in ["uflinux-settings", "uflinux-haptics"] {
        let _ = gettextrs::bindtextdomain(
            domain,
            option_env!("LOCALEDIR").unwrap_or("/usr/share/locale"),
        );
        let _ = gettextrs::bind_textdomain_codeset(domain, "UTF-8");
    }

    // Compatibility for existing user key bindings; the launcher owns its process.
    if std::env::args().any(|arg| arg == "--start-menu") {
        use std::os::unix::process::CommandExt;
        let error = std::process::Command::new("uflinux-desktop")
            .args(std::env::args_os().skip(1))
            .exec();
        eprintln!("Could not start the launcher: {error}");
        std::process::exit(1);
    }
    if std::env::args().any(|a| a == "--ai-chat") {
        chat::run();
        return;
    }
    app::run();
}
