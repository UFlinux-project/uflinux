//! The full Settings window. The module tree below is the same set of sources
//! the desktop shell compiles, with libadwaita available: `pages` is
//! `shared/pages/mod.rs`, which pulls in `app/src/pages/mod.rs` for the pages
//! only this window draws, and `widgets` is this crate's libadwaita backend.
#[path = "../../shared/app.rs"]
pub mod app;
#[path = "../../shared/append.rs"]
mod append;
#[path = "../../shared/auth.rs"]
mod auth;
#[path = "../../shared/pages/mod.rs"]
mod pages;
#[path = "../../shared/popup.rs"]
mod popup;
mod widgets;

fn main() {
    // Compatibility for existing user key bindings; the launcher owns its process.
    if std::env::args().any(|arg| arg == "--start-menu") {
        use std::os::unix::process::CommandExt;
        let error = std::process::Command::new("uflinux-desktop")
            .args(std::env::args_os().skip(1))
            .exec();
        eprintln!("Could not start the launcher: {error}");
        std::process::exit(1);
    }
    app::run();
}
