use super::*;
use settings_core::desktop::Desktop;
use std::cell::Cell;

const fn mark(s: &str) -> &str {
    s
}
pub(super) fn choice(
    app: &Rc<App>,
    group: &adw::PreferencesGroup,
    title: &str,
    items: &[&str],
    get: fn(&Desktop) -> u32,
    set: fn(&mut Desktop, u32),
) -> adw::ComboRow {
    let translated = items.iter().map(|s| tr(s)).collect::<Vec<_>>();
    let combo = combo_row(
        group,
        title,
        &translated.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
        0,
    );
    let flag = Rc::new(Cell::new(false));
    let guard = flag.clone();
    let weak = Rc::downgrade(app);
    combo.connect_selected_notify(move |c| {
        if !guard.get()
            && let Some(app) = weak.upgrade()
        {
            let mut appearance = app.appearance();
            set(&mut appearance.desktop, c.selected());
            app.execute(Action::SetAppearance { appearance }, None);
        }
    });
    let target = combo.downgrade();
    app.bind_for(Surface::Full, &combo, move |s| {
        if let Some(c) = target.upgrade() {
            flag.set(true);
            c.set_selected(get(&s.appearance.desktop));
            flag.set(false);
        }
    });
    combo
}
pub fn page(app: &Rc<App>, parent: &gtk::Box) {
    macro_rules! switch {
        ($group:expr,$title:literal,$key:ident) => {{
            let weak = Rc::downgrade(app);
            toggle(
                app,
                Surface::Full,
                &$group,
                $title,
                |s| s.appearance.desktop.$key,
                move |enabled| {
                    let mut appearance = weak
                        .upgrade()
                        .map(|app| app.appearance())
                        .unwrap_or_default();
                    appearance.desktop.$key = enabled;
                    Action::SetAppearance { appearance }
                },
            );
        }};
    }
    let bar = group(parent, "Taskbar");
    let layout_row = adw::ActionRow::builder()
        .title(tr("Desktop layout"))
        .activatable(true)
        .build();
    layout_row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    let weak = Rc::downgrade(app);
    layout_row.connect_activated(move |_| {
        if let Some(app) = weak.upgrade() {
            app.open_page("appearance")
        }
    });
    bar.add(&layout_row);
    choice(
        app,
        &bar,
        "Search",
        &[mark("Search box"), mark("Search icon"), mark("Hidden")],
        |d| d.search,
        |d, i| d.search = i,
    );
    switch!(bar, "Overview button", overview);
    switch!(bar, "Show desktop button", show_desktop);
    choice(
        app,
        &bar,
        "Running apps",
        &[mark("Current desktop"), mark("All desktops")],
        |d| d.all_desktops as u32,
        |d, i| d.all_desktops = i == 1,
    );

    let files = group(parent, "Search in Start and the taskbar");
    files.set_description(Some(&tr("Search requires UFlinux Files. Content matches are limited to folders with content indexing enabled.")));
    switch!(files, "Show search in Start menu", start_menu_search);
    switch!(files, "Include files", files);
    switch!(files, "Include hidden files", hidden);
    switch!(files, "Search file contents", content);

    let spaces = group(parent, "Virtual desktops");
    spaces.set_description(Some(&tr(
        "Move windows between desktops with Super+Ctrl+Shift+Left or Right.",
    )));
    choice(
        app,
        &spaces,
        "Desktops",
        &[mark("Dynamic"), mark("Single desktop")],
        |d| (!d.dynamic) as u32,
        |d, i| d.dynamic = i == 0,
    );
    switch!(spaces, "Open Overview from a hot corner", hot_corner);
    choice(
        app,
        &spaces,
        "Hot corner",
        &[
            mark("Top left"),
            mark("Top right"),
            mark("Bottom left"),
            mark("Bottom right"),
        ],
        |d| d.corner,
        |d, i| d.corner = i,
    );
    let delay = gtk::SpinButton::with_range(0., 1000., 50.);
    delay.set_numeric(true);
    spaces.add(&row("Corner delay (ms)", &delay));
    let weak = Rc::downgrade(app);
    delay.connect_value_changed(move |spin| {
        if let Some(app) = weak.upgrade() {
            let mut appearance = app.appearance();
            let value = spin.value_as_int() as u32;
            if appearance.desktop.delay != value {
                appearance.desktop.delay = value;
                app.execute(Action::SetAppearance { appearance }, None);
            }
        }
    });
    let target = delay.downgrade();
    app.bind_for(Surface::Full, &delay, move |s| {
        if let Some(spin) = target.upgrade() {
            spin.set_value(s.appearance.desktop.delay as f64)
        }
    });

    let performance = group(parent, "Performance");
    performance.set_description(Some(&tr(
        "Give the active app more CPU time under load and protect video memory for full-screen apps on supported GPUs.",
    )));
    switch!(performance, "Prioritize the active app", prioritize);

    let motion = group(parent, "Motion");
    motion.set_description(Some(&tr(
        "Automatic disables animations when software rendering is in use.",
    )));
    choice(
        app,
        &motion,
        "Reduced motion",
        &[mark("Automatic"), mark("On"), mark("Off")],
        |d| d.reduced_motion,
        |d, i| d.reduced_motion = i,
    );
    let effects = group(parent, "Animations");
    choice(
        app,
        &effects,
        "Animation speed",
        &[mark("Slow"), mark("Standard"), mark("Fast")],
        |d| d.animation_speed,
        |d, i| d.animation_speed = i,
    );
    switch!(effects, "Open windows", open);
    switch!(effects, "Close windows", close);
    switch!(effects, "Minimize and restore", minimize);
    switch!(effects, "Switch desktops", slide);
    switch!(effects, "Overview", spread);
    switch!(effects, "Move and resize windows", move_resize);
    switch!(effects, "Shell popups", popups);
    rules(app, parent);
    shortcuts(app, parent);
    let target = effects.downgrade();
    app.bind_for(Surface::Full, &effects, move |s| {
        if let Some(group) = target.upgrade() {
            group.set_sensitive(s.appearance.desktop.motion())
        }
    });
}

const BINDINGS: &[(&str, &str, &str)] = &[
    ("overview", mark("Overview"), "<Super>Tab"),
    ("show-desktop", mark("Show desktop"), "<Super>d"),
    ("snap", mark("Window snapping"), "<Super>z"),
    ("minimize", mark("Minimize window"), "<Super>m"),
    ("uflinux-files", mark("Files"), "<Super>e"),
    ("uflinux-settings", mark("Settings"), "<Super>i"),
];

fn shortcuts(app: &Rc<App>, parent: &gtk::Box) {
    let keys = group(parent, "Keyboard shortcuts");
    let reset = gtk::Button::with_label(&tr("Restore Defaults"));
    reset.add_css_class("pill");
    keys.set_header_suffix(Some(&reset));
    let weak = Rc::downgrade(app);
    reset.connect_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            let mut appearance = app.appearance();
            appearance.desktop.shortcuts.clear();
            app.execute(Action::SetAppearance { appearance }, None);
        }
    });
    for &(action, title, default) in BINDINGS {
        let shortcut = adw::ShortcutLabel::new(default);
        let item = adw::ActionRow::builder()
            .title(tr(title))
            .activatable(true)
            .build();
        item.add_suffix(&shortcut);
        keys.add(&item);
        let label = shortcut.downgrade();
        app.bind_for(Surface::Full, &item, move |s| {
            if let Some(label) = label.upgrade() {
                let key = s
                    .appearance
                    .desktop
                    .shortcuts
                    .get(action)
                    .map(String::as_str)
                    .unwrap_or(default);
                label.set_accelerator(key);
            }
        });
        let weak = Rc::downgrade(app);
        item.connect_activated(move |_| {
            let Some(app) = weak.upgrade() else { return };
            let dialog = adw::AlertDialog::builder()
                .heading(tr(title))
                .body(tr(
                    "Press a new shortcut with Super, Ctrl or Alt. Press Esc to cancel.",
                ))
                .build();
            dialog.add_response("cancel", &tr("Cancel"));
            dialog.set_close_response("cancel");
            let controller = gtk::EventControllerKey::new();
            controller.set_propagation_phase(gtk::PropagationPhase::Capture);
            let alert = dialog.downgrade();
            let owner = Rc::downgrade(&app);
            controller.connect_key_pressed(move |_, key, _, state| {
                use gtk::gdk::ModifierType as M;
                if key == gtk::gdk::Key::Escape {
                    return glib::Propagation::Proceed;
                }
                let mask = M::SUPER_MASK | M::CONTROL_MASK | M::ALT_MASK;
                let mods = state & (mask | M::SHIFT_MASK);
                if !mods.intersects(mask) || !gtk::accelerator_valid(key, mods) {
                    return glib::Propagation::Stop;
                }
                if let (Some(app), Some(dialog)) = (owner.upgrade(), alert.upgrade()) {
                    let chosen = gtk::accelerator_name(key.to_lower(), mods).to_string();
                    let mut appearance = app.appearance();
                    let keys = &mut appearance.desktop.shortcuts;
                    if BINDINGS.iter().any(|&(other, _, fallback)| {
                        other != action
                            && keys
                                .get(other)
                                .map(String::as_str)
                                .unwrap_or(fallback)
                                .eq_ignore_ascii_case(&chosen)
                    }) {
                        dialog.set_body(&tr(
                            "That shortcut is already in use. Try another combination.",
                        ));
                        return glib::Propagation::Stop;
                    }
                    keys.insert(action.into(), chosen);
                    dialog.close();
                    app.execute(Action::SetAppearance { appearance }, None);
                }
                glib::Propagation::Stop
            });
            dialog.add_controller(controller);
            dialog.present(app.parent().as_ref());
        });
    }
}

fn rules(app: &Rc<App>, parent: &gtk::Box) {
    let group = group(parent, "Window rules");
    group.set_description(Some(&tr(
        "Choose where apps open. The first matching rule applies to each new window.",
    )));
    let add = gtk::Button::with_label(&tr("New Rule"));
    add.add_css_class("pill");
    group.set_header_suffix(Some(&add));
    let weak = Rc::downgrade(app);
    add.connect_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            edit_rule(&app);
        }
    });
    let target = group.downgrade();
    let weak = Rc::downgrade(app);
    let list = std::cell::RefCell::new(Vec::new());
    let last = std::cell::RefCell::new(Vec::new());
    app.bind_for(Surface::Full, &group, move |s| {
        let Some(group) = target.upgrade() else {
            return;
        };
        let rules = &s.appearance.desktop.window_rules;
        if *last.borrow() == *rules {
            return;
        }
        last.borrow_mut().clone_from(rules);
        for item in list.borrow_mut().drain(..) {
            group.remove(&item);
        }
        for rule in rules {
            let remove = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text(tr("Remove rule"))
                .valign(gtk::Align::Center)
                .build();
            remove.add_css_class("flat");
            let mut parts = vec![
                tr(PLACEMENT
                    .get(rule.placement as usize)
                    .unwrap_or(&PLACEMENT[0]))
                .to_string(),
            ];
            if !rule.title.is_empty() {
                parts.push(rule.title.clone());
            }
            if !rule.output.is_empty() {
                parts.push(rule.output.clone());
            }
            if rule.workspace != 0 {
                parts.push(format!("{} {}", tr("Desktop"), rule.workspace));
            }
            let item = adw::ActionRow::builder()
                .use_markup(false)
                .title(&rule.app)
                .subtitle(parts.join(" · "))
                .build();
            item.add_suffix(&remove);
            let weak = weak.clone();
            let rule = rule.clone();
            remove.connect_clicked(move |_| {
                if let Some(app) = weak.upgrade() {
                    let mut appearance = app.appearance();
                    appearance.desktop.window_rules.retain(|r| r != &rule);
                    app.execute(Action::SetAppearance { appearance }, None);
                }
            });
            group.add(&item);
            list.borrow_mut().push(item);
        }
    });
}

const PLACEMENT: &[&str] = &[
    mark("Default position"),
    mark("Centered"),
    mark("Maximized"),
    mark("Full screen"),
    mark("Always on top"),
];

fn edit_rule(app: &Rc<App>) {
    let dialog = adw::AlertDialog::builder().heading(tr("New Window Rule"))
        .body(tr("Enter the application ID or X11 window class. Leave optional fields blank to match any title or display."))
        .build();
    let fields = adw::PreferencesGroup::new();
    let field = |name| {
        let row = adw::EntryRow::builder().title(tr(name)).build();
        fields.add(&row);
        row
    };
    let id = field(mark("Application ID"));
    let title = field(mark("Title contains"));
    let output = field(mark("Display connector"));
    let placement = combo_row(&fields, "Open as", PLACEMENT, 0);
    let workspace = gtk::SpinButton::with_range(0., 32., 1.);
    let target = row("Desktop", &workspace);
    target.set_property("subtitle", tr("0 uses the current desktop"));
    target.set_sensitive(app.appearance().desktop.dynamic);
    fields.add(&target);
    dialog.set_extra_child(Some(&fields));
    dialog.add_response("cancel", &tr("Cancel"));
    dialog.add_response("save", &tr("Add Rule"));
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    dialog.set_close_response("cancel");
    dialog.set_response_enabled("save", false);
    let weak = dialog.downgrade();
    id.connect_changed(move |id| {
        if let Some(dialog) = weak.upgrade() {
            dialog.set_response_enabled("save", !id.text().trim().is_empty());
        }
    });
    let weak = Rc::downgrade(app);
    dialog.connect_response(Some("save"), move |_, _| {
        let Some(app) = weak.upgrade() else { return };
        let mut appearance = app.appearance();
        let rules = &mut appearance.desktop.window_rules;
        let rule = settings_core::desktop::WindowRule {
            app: id.text().trim().into(),
            title: title.text().trim().into(),
            output: output.text().trim().into(),
            workspace: workspace.value_as_int() as u32,
            placement: placement.selected(),
        };
        if let Some(old) = rules
            .iter_mut()
            .find(|r| r.app == rule.app && r.title == rule.title)
        {
            *old = rule;
        } else {
            rules.push(rule);
        }
        app.execute(Action::SetAppearance { appearance }, None);
    });
    dialog.present(app.parent().as_ref());
}
