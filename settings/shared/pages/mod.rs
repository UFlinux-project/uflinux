mod audio;
mod displays;
mod network;
mod power;
// The pages below only ever appear in the full Settings window, so they are
// compiled by that application alone, with libadwaita. The desktop shell's copy
// of this module has no `full` and therefore no libadwaita at all.
#[cfg(uflinux_adwaita)]
#[path = "../../app/src/pages/mod.rs"]
mod full;
use crate::{
    app::{App, Surface},
    widgets::*,
};
// The libadwaita prelude re-exports the GTK one, so a page has the traits of
// whichever toolkit this binary links.
#[cfg(uflinux_adwaita)]
use adw::prelude::*;
pub use displays::confirmation as display_confirmation;
#[cfg(not(uflinux_adwaita))]
use gtk::prelude::*;
pub use network::authentication as network_auth;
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
    let name = crate::app::PAGES
        .iter()
        .find(|p| p.0 == page)
        .map(|p| p.1)
        .unwrap_or("Settings");
    parent.append(&title(name));
    if extra_page(app, page, parent) {
        return;
    }
    match page {
        "network" => network::page(app, parent),
        "audio" => audio::page(app, parent),
        "power" => power::page(app, parent),
        "displays" => displays::page(app, parent),
        _ => {}
    }
}
pub fn quick(app: &Rc<App>, parent: &gtk::Box, panel: &str) {
    let (title_text, settings_page) = match panel {
        "sound" => ("Sound", "audio"),
        "power" => ("Power", "power"),
        _ => ("Network", "network"),
    };
    parent.append(&title(title_text));
    match panel {
        "sound" => {
            audio::quick(app, parent);
        }
        "power" => {
            let status = description("");
            parent.append(&status);
            let target = status.downgrade();
            app.bind_for(Surface::Quick, &status, move |state| {
                if let Some(label) = target.upgrade() {
                    let text = if state.power.batteries.is_empty() {
                        "External power".into()
                    } else {
                        state
                            .power
                            .batteries
                            .iter()
                            .map(|battery| {
                                format!(
                                    "{}: {} · {}",
                                    battery.name,
                                    battery
                                        .percent
                                        .map(|p| format!("{p}%"))
                                        .unwrap_or_else(|| "Unknown charge".into()),
                                    battery.status
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    label.set_text(&text);
                }
            });
            displays::brightness(app, parent, Surface::Quick);
            let profiles = column();
            parent.append(&profiles);
            let target = profiles.downgrade();
            app.bind_for(Surface::Quick, &profiles, move |state| {
                if let Some(profiles) = target.upgrade() {
                    profiles.set_visible(state.power.available);
                }
            });
            power::profile(app, &profiles, Surface::Quick);
        }
        _ => {
            // No summary line and no master Networking switch here: the tabs
            // below already say which subsystem is on or off, and the whole
            // stack can be switched from the full settings page.
            network::tabs(app, parent, Surface::Quick, true);
            let auth = column();
            parent.append(&auth);
            app.quick_auth.replace(Some(auth));
        }
    }
    let settings = gtk::Button::with_label(&format!("{title_text} Settings…"));
    let weak = Rc::downgrade(app);
    settings.connect_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            app.open_page(settings_page);
        }
    });
    parent.append(&settings);
}
