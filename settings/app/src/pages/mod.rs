//! Detailed pages compiled only by the standalone Settings application.
use super::*;

// Flags a label that reaches a helper translating it later, so the extractor
// still sees it; the helper calls `tr` when the row is built.
pub(super) const fn mark(text: &str) -> &str {
    text
}

mod desktop;
mod graphics;
mod language;
pub(super) mod monitors;
mod nvidia;
mod performance;
mod pointing;
mod preferences;
mod printing;
mod remote_desktop;
mod screen_capture;
mod text;
mod themes;
mod tiling;
mod users;

/// Builds one of these pages, or reports that the name is not one of ours.
pub fn page(app: &Rc<App>, page: &str, parent: &gtk::Box) -> bool {
    match page {
        "performance" => performance::page(app, parent),
        "pointing-devices" => pointing::page(app, parent),
        "default-apps" => preferences::defaults(app, parent),
        "language" => language::page(app, parent),
        "datetime" => preferences::datetime(app, parent),
        "users" => users::page(app, parent),
        "appearance" => preferences::appearance(app, parent),
        "desktop" => desktop::page(app, parent),
        "graphics" => graphics::page(parent),
        "tiling" => tiling::page(app, parent),
        "screen-capture" => screen_capture::page(app, parent),
        "remote-desktop" => remote_desktop::page(app, parent),
        "printing" => printing::page(app, parent),
        "nvidia" => nvidia::page(app, parent),
        "about" => preferences::about(app, parent),
        _ => return false,
    };
    true
}
