use super::*;
use crate::menu_icons;
use settings_core::graphics::{self as gpu, Gpu, Kind, Preference};
use std::cell::RefCell;

#[derive(Clone)]
struct Entry {
    name: String,
    key: String,
    icon: String,
}

fn applications() -> Vec<Entry> {
    let mut apps = std::collections::BTreeMap::new();
    let mut insert = |app: gio_unix::DesktopAppInfo| {
        if !app.should_show() {
            return;
        }
        let Some(path) = app.filename() else { return };
        let Some(id) = app.id() else { return };
        let key = gpu::app_key(&id, &path, app.string("X-Flatpak").as_deref());
        apps.entry(key.clone()).or_insert_with(|| Entry {
            key,
            name: app.display_name().to_string(),
            icon: app
                .icon()
                .and_then(|i| i.to_string())
                .map(|i| i.to_string())
                .unwrap_or_default(),
        });
    };
    for info in gio::AppInfo::all() {
        if let Ok(app) = info.downcast() {
            insert(app)
        }
    }
    // GIO hides duplicate IDs. Store can launch a particular installation.
    for dir in [
        glib::user_data_dir().join("flatpak/exports/share/applications"),
        "/var/lib/flatpak/exports/share/applications".into(),
        "/usr/share/applications".into(),
    ] {
        for file in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if file.path().extension().is_some_and(|ext| ext == "desktop")
                && let Some(info) = gio_unix::DesktopAppInfo::from_filename(file.path())
            {
                insert(info)
            }
        }
    }
    let mut entries: Vec<_> = apps.into_values().collect();
    entries.sort_by_cached_key(|e| e.name.to_lowercase());
    entries
}

fn label(pref: &Preference, cards: &[Gpu]) -> String {
    match pref {
        Preference::Automatic => tr("Automatic").to_string(),
        Preference::PowerSaving => tr("Power saving").to_string(),
        Preference::HighPerformance => tr("High performance").to_string(),
        Preference::Device { name, .. } => gpu::resolve(cards, pref)
            .map(|g| g.name.clone())
            .unwrap_or_else(|| name.clone()),
    }
}

fn display(root: &gtk::Box, cards: &[Gpu], entries: &[Entry], prefs: gpu::Preferences) {
    while let Some(w) = root.first_child() {
        root.remove(&w)
    }
    let hardware = group(root, "Graphics cards");
    for gpu in cards {
        let kind = match gpu.kind {
            Kind::Integrated => tr("Integrated graphics"),
            Kind::Discrete => tr("Discrete graphics"),
            Kind::Unknown => tr("Graphics processor"),
        };
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(&gpu.name)
            .subtitle(format!("{kind}  ·  {}", gpu.driver))
            .build();
        row.add_prefix(&icon(menu_icons::hardware(gpu.kind), 24));
        hardware.add(&row);
    }
    let options = gpu::choices(cards);
    if options.len() == 1 {
        hardware.set_description(Some(&tr("GPU selection requires two or more compatible graphics cards. Applications currently use the system default.")));
        if prefs.is_empty() {
            return;
        }
    } else if cards
        .iter()
        .any(|g| gpu::resolve(cards, &g.preference()).is_none())
    {
        hardware.set_description(Some(&tr(
            "Some graphics drivers do not support selecting an individual card.",
        )));
    }
    let apps = group(root, "Application preferences");
    apps.set_description(Some(&tr("Fully quit and reopen an app to use its preferred GPU. Some apps choose their own graphics card.")));
    let filter = gtk::ToggleButton::with_label(&tr("Customized"));
    filter.add_css_class("pill");
    filter.set_valign(gtk::Align::Center);
    apps.set_header_suffix(Some(&filter));
    let search = gtk::SearchEntry::builder()
        .placeholder_text(tr("Search applications"))
        .build();
    apps.add(&search);
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    list.add_css_class("boxed-list");
    let empty = gtk::Label::new(Some(&tr("No matching applications")));
    empty.set_margin_top(22);
    empty.set_margin_bottom(22);
    empty.add_css_class("dim-label");
    list.set_placeholder(Some(&empty));
    root.append(&list);
    let customized = Rc::new(RefCell::new(prefs));
    let keys = Rc::new(entries.to_vec());
    let selected = customized.clone();
    let query = search.downgrade();
    let toggle = filter.downgrade();
    list.set_filter_func(move |row| {
        let Some(app) = keys.get(row.index() as usize) else {
            return false;
        };
        if toggle.upgrade().is_some_and(|t| t.is_active())
            && !selected.borrow().contains_key(&app.key)
        {
            return false;
        }
        let q = query
            .upgrade()
            .map(|s| s.text().to_lowercase())
            .unwrap_or_default();
        q.is_empty() || app.name.to_lowercase().contains(&q) || app.key.to_lowercase().contains(&q)
    });
    let weak = list.downgrade();
    filter.connect_toggled(move |_| {
        if let Some(l) = weak.upgrade() {
            l.invalidate_filter()
        }
    });
    let weak = list.downgrade();
    search.connect_search_changed(move |_| {
        if let Some(l) = weak.upgrade() {
            l.invalidate_filter()
        }
    });
    let cards = Rc::new(cards.to_vec());
    let options = Rc::new(options);
    let can_choose = options.len() > 1;
    for app in entries {
        let row = adw::ActionRow::builder()
            .title(&app.name)
            .use_markup(false)
            .subtitle_lines(2)
            .build();
        let image = gio::Icon::for_string(&app.icon)
            .map(|i| gtk::Image::from_gicon(&i))
            .unwrap_or_else(|_| icon("application-x-executable-symbolic", 32));
        image.set_pixel_size(32);
        row.add_prefix(&image);
        let reset = gtk::Button::from_icon_name("uflinux-menu-edit-undo-symbolic");
        reset.add_css_class("flat");
        reset.set_tooltip_text(Some(&tr("Reset to Automatic")));
        reset.set_valign(gtk::Align::Center);
        row.add_suffix(&reset);
        let button = gtk::MenuButton::builder()
            .valign(gtk::Align::Center)
            .always_show_arrow(true)
            .build();
        button.add_css_class("flat");
        button.set_widget_name("graphics-picker");
        row.add_suffix(&button);
        row.set_activatable_widget(Some(&button));
        let key = app.key.clone();
        let hardware = cards.clone();
        let cards = cards.clone();
        let prefs = customized.clone();
        let weak = (
            row.downgrade(),
            button.downgrade(),
            reset.downgrade(),
            list.downgrade(),
        );
        let update = Rc::new(move |new: Option<Preference>| {
            let (Some(row), Some(button), Some(reset), Some(list)) = (
                weak.0.upgrade(),
                weak.1.upgrade(),
                weak.2.upgrade(),
                weak.3.upgrade(),
            ) else {
                return;
            };
            let changed = new.is_some();
            if let Some(choice) = new {
                button.popdown();
                if let Err(message) = gpu::save(&key, &choice) {
                    toast(row.root().and_downcast::<gtk::Window>().as_ref(), &message);
                    return;
                }
                if choice == Preference::Automatic {
                    prefs.borrow_mut().remove(&key);
                } else {
                    prefs.borrow_mut().insert(key.clone(), choice);
                }
            }
            let saved = prefs.borrow().get(&key).cloned().unwrap_or_default();
            let source = if key.starts_with("flatpak:user:") {
                tr("Flatpak (user)")
            } else if key.starts_with("flatpak:") {
                tr("Flatpak (system)")
            } else {
                tr("Native")
            };
            let device = if saved == Preference::Automatic {
                tr("System default").to_string()
            } else {
                gpu::resolve(&cards, &saved)
                    .map(|g| g.name.clone())
                    .unwrap_or_else(|| tr("GPU unavailable · Using Automatic").to_string())
            };
            let device = if let Preference::Device { name, .. } = &saved
                && gpu::resolve(&cards, &saved).is_none()
            {
                format!("{name}  ·  {device}")
            } else {
                device
            };
            row.set_subtitle(&format!("{source}  ·  {device}"));
            reset.set_visible(saved != Preference::Automatic);
            let name = if matches!(saved, Preference::Device { .. }) {
                tr("Specific GPU").to_string()
            } else {
                label(&saved, &cards)
            };
            menu_icons::set_menu(&button, &name, menu_icons::choice(&cards, &saved));
            button.set_sensitive(can_choose);
            if changed {
                list.invalidate_filter();
            }
        });
        let apply = update.clone();
        reset.connect_clicked(move |_| apply(Some(Preference::Automatic)));
        let apply = update.clone();
        let choices = options.clone();
        button.set_create_popup_func(move |b| {
            let pop = gtk::Popover::new();
            pop.add_css_class("menu");
            let column = gtk::Box::new(gtk::Orientation::Vertical, 2);
            let mut first = true;
            for option in choices.iter() {
                if first && matches!(option, Preference::Device { .. }) {
                    column.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
                    let title = gtk::Label::new(Some(&tr("Specific GPU")));
                    title.add_css_class("caption-heading");
                    title.set_halign(gtk::Align::Start);
                    title.set_margin_start(10);
                    column.append(&title);
                    first = false;
                }
                let item = menu_icons::button(
                    &label(option, &hardware),
                    menu_icons::choice(&hardware, option),
                );
                let choice = option.clone();
                let apply = apply.clone();
                item.connect_clicked(move |_| apply(Some(choice.clone())));
                column.append(&item);
            }
            pop.set_child(Some(&column));
            b.set_popover(Some(&pop));
        });
        list.append(&row);
        update(None);
    }
}

pub fn page(app: &Rc<App>, parent: &gtk::Box) {
    let rendering = group(parent, "Desktop rendering");
    if matches!(
        std::env::var("UFLINUX_FRAME_SCHEDULER").as_deref(),
        Ok("adaptive" | "mutter" | "immediate")
    ) {
        rendering.set_description(Some(&tr(
            "UFLINUX_FRAME_SCHEDULER overrides this preference. Sign in without it to use your selection.",
        )));
    }
    let scheduler = super::desktop::choice(
        app,
        &rendering,
        "Frame scheduler",
        &[
            mark("Adaptive (default)"),
            mark("Mutter"),
            mark("Immediate"),
        ],
        |d| d.frame_scheduler,
        |d, i| d.frame_scheduler = i,
    );
    let describe = |row: &adw::ComboRow| {
        row.set_subtitle(&match row.selected() {
            1 => tr("Use Mutter’s built-in frame timing."),
            2 => tr("Start rendering as early as possible. This can increase input latency."),
            _ => tr("Adjust timing to each display’s refresh rate and recover from missed frames."),
        });
    };
    describe(&scheduler);
    scheduler.connect_selected_notify(describe);

    let stack = adw::ViewStack::builder()
        .vhomogeneous(false)
        .enable_transitions(true)
        .transition_duration(150)
        .build();
    stack.set_widget_name("page-tabs");
    let switcher = flyout::inline_switcher(&stack);
    parent.append(&flyout::scrolling_tabs(&switcher));
    parent.append(&stack);

    let applications = gtk::Box::new(gtk::Orientation::Vertical, 16);
    application_preferences(&applications);
    stack.add_titled_with_icon(
        &applications,
        Some("applications"),
        &tr("Applications"),
        "application-x-executable-symbolic",
    );

    let driver = gtk::Box::new(gtk::Orientation::Vertical, 16);
    driver.set_widget_name("nvidia");
    super::nvidia::page(app, &driver);
    stack.add_titled_with_icon(
        &driver,
        Some("nvidia"),
        &tr("NVIDIA Graphics"),
        "applications-graphics-symbolic",
    );
}

fn application_preferences(parent: &gtk::Box) {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 16);
    parent.append(&root);
    let spinner = gtk::Spinner::new();
    spinner.start();
    root.append(&spinner);
    let generation = Rc::new(std::cell::Cell::new(0_u64));
    let weak = root.downgrade();
    let reload = Rc::new(move || {
        let weak = weak.clone();
        let generation = generation.clone();
        let current = generation.get() + 1;
        generation.set(current);
        glib::spawn_future_local(async move {
            glib::timeout_future(std::time::Duration::from_millis(100)).await;
            if generation.get() != current || weak.upgrade().is_none() {
                return;
            }
            let Ok((cards, apps)) = gio::spawn_blocking(|| {
                gpu::probe();
                (gpu::devices(), applications())
            })
            .await
            else {
                return;
            };
            if generation.get() == current
                && let Some(root) = weak.upgrade()
            {
                display(&root, &cards, &apps, gpu::load())
            }
        });
    });
    reload();
    let monitor = gio::File::for_path("/dev/dri")
        .monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
        .ok();
    if let Some(m) = &monitor {
        let reload = reload.clone();
        m.connect_changed(move |_, file, _, _| {
            if file
                .basename()
                .is_some_and(|name| name.to_string_lossy().starts_with("renderD"))
            {
                reload()
            }
        });
    }
    let apps = gio::AppInfoMonitor::get();
    let id = RefCell::new(Some(apps.connect_changed(move |_| reload())));
    root.connect_destroy(move |_| {
        if let Some(m) = &monitor {
            m.cancel();
        }
        if let Some(id) = id.take() {
            apps.disconnect(id)
        }
    });
}
