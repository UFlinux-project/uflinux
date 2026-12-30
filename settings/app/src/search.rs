//! The index contains strings only. Resolve a target against the active page
//! after activation, including when the initial snapshot has not arrived yet.
use crate::{
    app::App,
    widgets::{page_icon, tr},
};
use adw::prelude::*;
use settings_core::Displays;
use std::{cell::RefCell, rc::Rc};

/// The shared index lives with the page table it resolves against.
use crate::app::search_index::{Destination, DisplayTargets, index, rank};

/// Marks a literal as interface text for the message extractor; see `app/src/pages/mod.rs`.
const fn mark(text: &str) -> &str {
    text
}

thread_local! {
    /// Where each visible result row leads, keyed by the row widget. The list is
    /// rebuilt whole, so the table is emptied with it and a freed widget can never
    /// be read as a row of a later list.
    static ROWS: RefCell<std::collections::HashMap<usize, Destination>> =
        RefCell::new(std::collections::HashMap::new());
}

pub fn refresh_availability(app: &App, previous: &Displays, current: &Displays) {
    if DisplayTargets::new(previous) != DisplayTargets::new(current)
        && let Some(entry) = app.search_entry.upgrade()
        && !entry.text().is_empty()
    {
        entry.emit_by_name::<()>("changed", &[]);
    }
}

pub fn install(
    app: &Rc<App>,
    window: &adw::ApplicationWindow,
    split: &adw::NavigationSplitView,
    search: &gtk::SearchEntry,
    sidebar: &gtk::Stack,
) {
    app.search_entry.set(Some(search));
    let entries = Rc::new(std::cell::LazyCell::new(index));
    let list = gtk::ListBox::new();
    list.add_css_class("navigation-sidebar");
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    sidebar.add_named(&scroll, Some("matches"));
    let (pages, rows, found, index) = (
        sidebar.downgrade(),
        list.downgrade(),
        Rc::new(RefCell::new(Vec::new())),
        entries.clone(),
    );

    // The benchmark flag is read once. The handler below runs on every
    // keystroke, and reading the environment there is the measurement's own
    // cost, paid even in a release build that never asks for it.
    static BENCH: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let bench = *BENCH.get_or_init(|| std::env::var_os("UFLINUX_SETTINGS_BENCH").is_some());
    let settings = Rc::downgrade(app);
    // One answer per pause in the typing, not one per character. Ranking the whole
    // index and rebuilding every result row on each keystroke meant that typing
    // "bluetooth" built the same list ten times and the user read the last one;
    // the field still echoes what is typed, because only the results wait.
    let scheduled: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    let pending: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let run: Rc<dyn Fn(&str)> = Rc::new(move |text| {
        let (Some(pages), Some(rows)) = (pages.upgrade(), rows.upgrade()) else {
            return;
        };
        if !text.is_empty() && bench {
            let started = std::time::Instant::now();
            rows.add_tick_callback(move |_, _| {
                eprintln!("UFLINUX_SEARCH_READY_US={}", started.elapsed().as_micros());
                glib::ControlFlow::Break
            });
        }
        let mut found = found.borrow_mut();
        if text.is_empty() {
            found.clear();
        } else {
            *found = rank(&index, text);
            if let Some(app) = settings.upgrade() {
                let state = app.state.borrow();
                let monitors = DisplayTargets::new(&state.displays);
                found.retain(|i| {
                    let dest = index[*i].destination;
                    (state.bluetooth.available || dest.page != "bluetooth")
                        && (state.haptics.visible() || dest.page != "haptics")
                        && monitors.includes(dest)
                });
            }
        }
        // Rows are thrown away and built again, so a row is only ever asked about
        // while the table that made it is the one on screen.
        ROWS.with(|rows_by_widget| rows_by_widget.borrow_mut().clear());
        rows.remove_all();
        if text.trim().is_empty() {
            pages.set_visible_child_name("pages");
            return;
        }
        if found.is_empty() {
            if pages.child_by_name("empty").is_none() {
                let empty = adw::StatusPage::builder()
                    .icon_name("system-search-symbolic")
                    .title(tr("No Results"))
                    .description(tr("Try a different search."))
                    .build();
                empty.add_css_class("compact");
                pages.add_named(&empty, Some("empty"));
            }
            pages.set_visible_child_name("empty");
            return;
        }
        for &idx in found.iter() {
            let e = &index[idx];
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            line.append(&gtk::Image::from_icon_name(page_icon(e.destination.page)));
            let labels = gtk::Box::new(gtk::Orientation::Vertical, 2);
            let label = gtk::Label::builder()
                .label(&e.name)
                .xalign(0.)
                .wrap(true)
                .build();
            labels.append(&label);
            if !e.destination.target.is_empty() {
                let parent = gtk::Label::builder()
                    .label(&e.parent)
                    .xalign(0.)
                    .wrap(true)
                    .build();
                parent.add_css_class("caption");
                parent.add_css_class("dim-label");
                labels.append(&parent);
            }
            line.append(&labels);
            rows.append(&line);
            // The answer travels with the row that shows it. Reading it back by
            // position meant that a click landing while the list was being rebuilt
            // opened whatever happened to sit at that number by then.
            if let Some(row) = rows.last_child() {
                ROWS.with(|rows_by_widget| {
                    rows_by_widget
                        .borrow_mut()
                        .insert(row.as_ptr() as usize, index[idx].destination);
                });
            }
        }
        pages.set_visible_child_name("matches");
        rows.select_row(rows.row_at_index(0).as_ref());
        if let Some(scroll) = rows
            .ancestor(gtk::ScrolledWindow::static_type())
            .and_downcast::<gtk::ScrolledWindow>()
        {
            scroll.vadjustment().set_value(0.);
        }
    });
    let waiting = pending.clone();
    let answer = run.clone();
    let armed = scheduled.clone();
    search.connect_search_changed(move |entry| {
        let text = entry.text().to_string();
        // Whatever was armed for the last keystroke answers this one instead.
        if let Some(id) = armed.borrow_mut().take() {
            id.remove();
        }
        if text.trim().is_empty() {
            // An empty field is not a query in progress: the pages come back at
            // once, without waiting out a pause in the typing.
            *waiting.borrow_mut() = None;
            answer("");
            return;
        }
        *waiting.borrow_mut() = Some(text);
        let due = waiting.clone();
        let timer = armed.clone();
        let answer = answer.clone();
        *armed.borrow_mut() = Some(glib::timeout_add_local_once(
            std::time::Duration::from_millis(120),
            move || {
                // GLib retires this one-shot source when the callback returns.
                // Clear its handle before rendering can trigger another search.
                timer.borrow_mut().take();
                let query = due.borrow_mut().take();
                if let Some(text) = query {
                    answer(&text);
                }
            },
        ));
    });
    let weak = Rc::downgrade(app);
    let entry = search.downgrade();
    list.connect_row_activated(move |_, row| {
        let Some(app) = weak.upgrade() else { return };
        let Some(dest) = ROWS.with(|rows| rows.borrow().get(&(row.as_ptr() as usize)).copied())
        else {
            return;
        };
        if let Some(entry) = entry.upgrade() {
            entry.set_text("");
        }
        app.open_page(dest.page);
        app.destination.set(Some(dest));
        reveal(&app);
    });
    let rows = list.downgrade();
    let waiting = pending.clone();
    let answer = run.clone();
    search.connect_activate(move |_| {
        // Enter is the end of the query, not another keystroke.
        if let Some(id) = scheduled.borrow_mut().take() {
            id.remove();
        }
        let query = waiting.borrow_mut().take();
        if let Some(text) = query {
            answer(&text);
        }
        if let Some(list) = rows.upgrade()
            && let Some(row) = list.selected_row()
        {
            list.emit_by_name::<()>("row-activated", &[&row]);
        }
    });
    search.connect_stop_search(|entry| entry.set_text(""));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (entry, layout, rows) = (search.downgrade(), split.downgrade(), list.downgrade());
    let host = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, state| {
        use gtk::gdk::{Key, ModifierType};
        if host
            .upgrade()
            .is_some_and(|window| window.visible_dialog().is_some())
        {
            return glib::Propagation::Proceed;
        }
        let (Some(entry), Some(layout), Some(rows)) =
            (entry.upgrade(), layout.upgrade(), rows.upgrade())
        else {
            return glib::Propagation::Proceed;
        };
        if key == Key::f && state.contains(ModifierType::CONTROL_MASK) {
            if layout.is_collapsed() {
                layout.set_show_content(false);
            }
            entry.grab_focus();
            entry.select_region(0, -1);
        } else if !entry.text().is_empty() && key == Key::Escape {
            entry.set_text("");
            entry.grab_focus();
        } else if !entry.text().is_empty()
            && matches!(key, Key::Up | Key::Down)
            && entry
                .root()
                .and_then(|root| root.focus())
                .is_some_and(|w| w.is_ancestor(&entry) || w.is_ancestor(&rows))
        {
            let idx =
                rows.selected_row().map_or(0, |r| r.index()) + if key == Key::Up { -1 } else { 1 };
            if let Some(row) = rows.row_at_index(idx.max(0)) {
                rows.select_row(Some(&row));
                row.grab_focus();
                entry.grab_focus();
                entry.set_position(-1);
            }
        } else {
            return glib::Propagation::Proceed;
        }
        glib::Propagation::Stop
    });
    window.add_controller(keys);
}

fn find(root: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
    if !root.is_visible() {
        return None;
    }
    if root.widget_name() == name
        || root
            .downcast_ref::<adw::PreferencesRow>()
            .is_some_and(|row| row.title() == tr(name))
        || root
            .downcast_ref::<adw::PreferencesGroup>()
            .is_some_and(|group| group.title() == tr(name))
    {
        return Some(root.clone());
    }
    if let Some(stack) = root.downcast_ref::<adw::ViewStack>() {
        return stack
            .visible_child()
            .and_then(|current| find(&current, name));
    }
    if let Some(stack) = root.downcast_ref::<gtk::Stack>() {
        return stack
            .visible_child()
            .and_then(|current| find(&current, name));
    }
    let mut child = root.first_child();
    while let Some(w) = child {
        if let Some(found) = find(&w, name) {
            return Some(found);
        }
        child = w.next_sibling();
    }
    None
}

pub fn reveal(app: &Rc<App>) {
    let Some(dest) = app.destination.get() else {
        return;
    };
    let Some(root) = app.stack.borrow().as_ref().and_then(|s| s.visible_child()) else {
        return;
    };
    let Some(body) = find(&root, "page-content") else {
        return;
    };
    if body.has_css_class("loading") {
        return;
    }
    app.destination.set(None);
    if dest.page == "displays"
        && let Some(monitors) = find(&body, "monitors").and_downcast::<adw::ViewStack>()
        && let Some(name) = dest.capable_monitor(
            &app.state.borrow().displays,
            monitors.visible_child_name().as_deref(),
        )
    {
        monitors.set_visible_child_name(name);
    }
    if let Some(tabs) = find(&body, "page-tabs").and_downcast::<adw::ViewStack>() {
        let tab = match dest.target {
            "Install the NVIDIA driver" | "NVIDIA graphics cards" => "nvidia",
            "Device profiles" | "Applications" | "Mute output" => "output",
            "Mute microphone" => "input",
            "Other users" | "Sign-in screen" | "Sign-in theme" | "Sign-in background" => "Manage",
            name => name,
        };
        if let Some(child) = tabs.child_by_name(tab)
            && child.is_visible()
            && tabs.page(&child).is_visible()
        {
            tabs.set_visible_child(&child);
        }
    }
    if dest.target.is_empty() {
        if let Some(scroll) = body
            .ancestor(gtk::ScrolledWindow::static_type())
            .and_downcast::<gtk::ScrolledWindow>()
        {
            scroll.vadjustment().set_value(0.);
        }
        body.child_focus(gtk::DirectionType::TabForward);
        return;
    }
    let target = find(&body, dest.target).or_else(|| {
        if matches!(dest.target, "bluetooth-scan" | "bluetooth-receive") {
            find(&body, "bluetooth-power").or_else(|| find(&body, "Bluetooth"))
        } else {
            None
        }
    });
    let Some(target) = target else {
        app.toast(mark("This setting is unavailable on this device."));
        return;
    };
    if target.has_css_class("subpage")
        && let Some(row) = target.downcast_ref::<adw::ActionRow>()
    {
        adw::prelude::ActionRowExt::activate(row);
        return;
    }
    target.add_css_class("search-target");
    // How long the destination of a search is given to become able to hold the keyboard.
    const FOCUS_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
    let asked = std::time::Instant::now();
    target.add_tick_callback(move |target, _| {
        // A row in a page that this jump itself built holds neither the keyboard nor a
        // position to scroll to before it has an allocation, and the frame on which GTK
        // gives it one is not the frame on which the row was added. Retrying one frame
        // covered a machine that lays a page out in a frame; a machine that spends seconds
        // on a page needs the wait measured in clock time instead, so that the destination
        // of a search takes the keyboard on a slow device as surely as it does on a fast
        // one. Each frame asks the row again while the wait lasts. A row that will not take
        // the keyboard whatever it is given spends the wait and falls back below, as it
        // always has, and the scroll follows the same answer it always read.
        if target.height() == 0 {
            if asked.elapsed() < FOCUS_WAIT {
                return glib::ControlFlow::Continue;
            }
        } else if !target.grab_focus() && asked.elapsed() < FOCUS_WAIT {
            return glib::ControlFlow::Continue;
        }
        if !target.has_focus() {
            target.child_focus(gtk::DirectionType::TabForward);
        }
        if let Some(scroll) = target
            .ancestor(gtk::ScrolledWindow::static_type())
            .and_downcast::<gtk::ScrolledWindow>()
            && let Some(content) = scroll.child()
            && let Some(bounds) = target.compute_bounds(&content)
        {
            scroll.vadjustment().set_value(f64::from(bounds.y()) - 16.);
        }
        glib::ControlFlow::Break
    });
    let weak = target.downgrade();
    glib::timeout_add_local_once(std::time::Duration::from_millis(1600), move || {
        if let Some(target) = weak.upgrade() {
            target.remove_css_class("search-target");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{PAGES, search_index::Destination};
    #[test]
    fn display_search_selects_a_capable_monitor_even_when_the_feature_is_off() {
        let vrr = Destination {
            page: "displays",
            target: "Variable refresh rate",
        };
        let hdr = Destination {
            page: "displays",
            target: "High dynamic range (HDR)",
        };
        let mut displays = Displays {
            available: true,
            outputs: ["HDMI-1", "DP-1", "DP-2"]
                .map(|name| settings_core::Output {
                    name: name.into(),
                    enabled: true,
                    ..Default::default()
                })
                .into(),
            ..Default::default()
        };
        assert_eq!(vrr.capable_monitor(&displays, None), None);
        assert!(!DisplayTargets::new(&displays).includes(vrr));
        assert!(DisplayTargets::new(&displays).includes(hdr));
        displays.outputs[1].adaptive_sync_control = true;
        assert!(DisplayTargets::new(&displays).includes(vrr));
        displays.outputs[2].adaptive_sync_control = true;
        assert_eq!(vrr.capable_monitor(&displays, Some("HDMI-1")), Some("DP-1"));
        assert_eq!(vrr.capable_monitor(&displays, Some("DP-2")), Some("DP-2"));
        displays.outputs[0].hdr_control = true;
        assert_eq!(hdr.capable_monitor(&displays, Some("DP-2")), Some("HDMI-1"));
        displays.available = false;
        assert!(!DisplayTargets::new(&displays).includes(vrr));
        assert!(!DisplayTargets::new(&displays).includes(hdr));
        assert_eq!(hdr.capable_monitor(&displays, None), None);
        assert_eq!(vrr.capable_monitor(&displays, None), None);
    }

    #[test]
    fn ranked_destinations() {
        let entries = index();
        for (q, page, target) in [
            (" Wi-Fi ", "network", "wifi"),
            ("microhpone", "audio", "input"),
            ("clock", "datetime", "Automatic date and time"),
            ("flash", "screen-capture", "Flash screen when capturing"),
            ("vrr", "displays", "Variable refresh rate"),
            ("hdr", "displays", "High dynamic range (HDR)"),
            ("high dynamic range", "displays", "High dynamic range (HDR)"),
            ("delay", "screen-capture", "Delay before capture (seconds)"),
            ("capture target", "screen-capture", "Capture target"),
            ("audio source", "screen-capture", "Audio"),
            ("window previews", "appearance", "Window previews"),
            ("sleep", "power", "Inactivity"),
            (
                "spectre",
                "performance",
                "Workarounds for CPU vulnerabilities",
            ),
            ("printer", "printing", "Printers"),
            ("wallpaper", "appearance", "Background"),
            ("login wallpaper", "users", "Sign-in background"),
            ("edit profile", "users", "My Account"),
            ("login privacy", "users", "Sign-in screen"),
            ("administrator", "users", "Other users"),
            ("Sound", "audio", ""),
            ("screen codec", "screen-capture", "Advanced"),
            ("power mode", "power", "Power mode"),
            ("frame pacing", "graphics", "Frame scheduler"),
            ("nvidia graphics", "graphics", "nvidia"),
            ("nvidia driver", "graphics", "Install the NVIDIA driver"),
        ] {
            assert_eq!(
                entries[rank(&entries, q)[0]].destination,
                Destination { page, target },
                "{q}"
            );
        }
        for q in ["", "  ", "xyzzy"] {
            assert!(rank(&entries, q).is_empty());
        }
        let hits = rank(&entries, "codec");
        for page in ["screen-capture", "remote-desktop"] {
            assert!(hits.iter().any(|i| entries[*i].destination.page == page));
        }
        assert!(
            entries
                .iter()
                .all(|e| PAGES.iter().any(|p| p.0 == e.destination.page))
        );
    }
}
