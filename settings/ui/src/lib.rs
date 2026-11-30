//! Reusable Settings controls for the desktop and full Settings applications.
//! The same sources compile a second time, with libadwaita, as the Settings
//! window; see ../app/src/main.rs.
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
#[path = "../../shared/widgets.rs"]
mod widgets;
