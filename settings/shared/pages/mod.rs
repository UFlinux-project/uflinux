mod audio;
pub mod bluetooth;
mod displays;
mod flyout;
pub(crate) mod haptics;
pub(crate) use flyout::{panel_height, scroll as quick_scroll};
mod network;
pub(crate) mod network_addresses;
pub(crate) mod power;
mod power_limits;
// Only the standalone Settings application includes the full page catalog.
#[cfg(uflinux_adwaita)]
#[path = "../../app/src/pages/mod.rs"]
mod full;
use crate::{
    app::{App, Surface},
    widgets::*,
};
use adw::prelude::*;
pub use displays::confirmation as display_confirmation;
#[cfg(uflinux_adwaita)]
pub(crate) use displays::seconds_left as display_seconds_left;
pub use network::authentication as network_auth;
pub(crate) use network::connection as configure_network_connection;
use settings_core::*;
use std::rc::Rc;

/// Pages this interface does not draw. `true` means one of them was built.
#[cfg(uflinux_adwaita)]
fn extra_page(app: &Rc<App>, page: &str, parent: &gtk::Box) -> bool {
    full::page(app, page, parent)
}
#[cfg(not(uflinux_adwaita))]
fn extra_page(_app: &Rc<App>, _page: &str, _parent: &gtk::Box) -> bool {
    false
}

pub fn build(app: &Rc<App>, page: &str, parent: &gtk::Box) {
    #[cfg(not(uflinux_adwaita))]
    let name = crate::app::PAGES
        .iter()
        .find(|p| p.0 == page)
        .map(|p| p.1)
        .unwrap_or("Settings");
    #[cfg(not(uflinux_adwaita))]
    parent.append(&title(name));
    if extra_page(app, page, parent) {
        if page == "pointing-devices" {
            haptics::discovery(app, parent, true);
        }
        return;
    }
    match page {
        "bluetooth" => bluetooth::build(app, parent, Surface::Full),
        "haptics" => haptics::page(app, parent),
        "network" => network::page(app, parent),
        "audio" => audio::page(app, parent),
        "power" => power::page(app, parent),
        "displays" => displays::page(app, parent),
        _ => {}
    }
}

pub fn quick(app: &Rc<App>, parent: &gtk::Box, panel: &str) {
    parent.set_spacing(8);
    match panel {
        "bluetooth" => bluetooth::build(app, parent, Surface::Quick),
        "sound" => audio::quick(app, parent),
        "power" => power::quick(app, parent),
        _ => {
            network::tabs(app, parent, Surface::Quick, true);
            let auth = column();
            let target = auth.downgrade();
            app.bind_for(Surface::Quick, &auth, move |s| {
                if let Some(area) = target.upgrade() {
                    area.set_visible(s.network.authentication.is_some());
                }
            });
            parent.append(&auth);
            app.quick_auth.replace(Some(auth));
        }
    }
}
