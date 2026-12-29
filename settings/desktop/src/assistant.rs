use gtk::prelude::*;
use settings_core::{
    ai::{Config, State},
    assistant,
};

pub fn wizard(chat: bool) -> gtk::ToggleButton {
    let button = gtk::ToggleButton::builder()
        .icon_name("tools-wizard")
        .valign(gtk::Align::Center)
        .build();
    button.add_css_class("flat");
    let refresh = move |b: &gtk::ToggleButton, state: State| {
        b.set_visible(state != State::Disabled);
        b.set_tooltip_text(Some(&if state == State::Unconfigured {
            crate::tr("Set up UFlinux AI")
        } else if chat {
            crate::tr("Ask UFlinux AI")
        } else {
            crate::tr("Search by meaning in approved folders")
        }));
        if state != State::Ready {
            b.set_active(false);
        }
    };
    refresh(&button, Config::load().state());
    let weak = button.downgrade();
    let subscription = assistant::watch(move |state| {
        if let Some(b) = weak.upgrade() {
            refresh(&b, state)
        }
    });
    button.connect_toggled(move |b| {
        let _ = &subscription;
        if b.is_active()
            && (chat
                || !Config::load()
                    .active()
                    .is_some_and(settings_core::ai::Profile::searchable))
        {
            b.set_active(false);
            assistant::open(chat);
        }
    });
    button
}

/// The entry occupies the full pill. Leave its native clear button available.
pub fn search_bar(entry: &gtk::SearchEntry) -> (gtk::Overlay, gtk::ToggleButton) {
    let area = gtk::Overlay::new();
    area.set_child(Some(entry));
    let button = wizard(false);
    button.add_css_class("search-wand");
    button.set_halign(gtk::Align::End);
    area.add_overlay(&button);
    button
        .bind_property("visible", &area, "name")
        .transform_to(|_, visible: bool| Some(if visible { "with-wand" } else { "plain-search" }))
        .sync_create()
        .build();
    (area, button)
}
