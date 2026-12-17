use super::*;
use std::{cell::RefCell, fs};

pub fn defaults(app: &Rc<App>, parent: &gtk::Box) {
    let internet = group(parent, "Internet");
    let documents = group(parent, "Files and Documents");
    let media = group(parent, "Media");
    for (name, types) in [
        (
            "Web browser",
            vec!["x-scheme-handler/http", "x-scheme-handler/https"],
        ),
        ("Email", vec!["x-scheme-handler/mailto"]),
        ("File manager", vec!["inode/directory"]),
        ("Text", vec!["text/plain"]),
        ("PDF", vec!["application/pdf"]),
        ("Images", vec!["image/png", "image/jpeg", "image/webp"]),
        ("Music", vec!["audio/mpeg", "audio/ogg", "audio/flac"]),
        ("Video", vec!["video/mp4", "video/x-matroska"]),
    ] {
        let mut choices = Vec::<gio::AppInfo>::new();
        for mime in &types {
            for candidate in gio::AppInfo::all_for_type(mime) {
                if !choices.iter().any(|a| a.equal(&candidate)) {
                    choices.push(candidate);
                }
            }
        }
        let group = match name {
            "Web browser" | "Email" => &internet,
            "Images" | "Music" | "Video" => &media,
            _ => &documents,
        };
        let symbol = match name {
            "Web browser" => "web-browser-symbolic",
            "Email" => "mail-unread-symbolic",
            "File manager" => "folder-symbolic",
            "Text" => "text-x-generic-symbolic",
            "Images" => "image-x-generic-symbolic",
            "Music" => "audio-x-generic-symbolic",
            "Video" => "video-x-generic-symbolic",
            _ => "x-office-document-symbolic",
        };
        if choices.is_empty() {
            let row = info(name, "No application installed", symbol);
            row.set_sensitive(false);
            group.add(&row);
            continue;
        }
        let names = choices
            .iter()
            .map(|a| a.display_name().to_string())
            .collect::<Vec<_>>();
        let refs = names.iter().map(String::as_str).collect::<Vec<_>>();
        let current = gio::AppInfo::default_for_type(types[0], false);
        let drop = combo_row(
            group,
            name,
            &refs,
            current
                .as_ref()
                .and_then(|c| choices.iter().position(|a| a.equal(c)))
                .map(|p| p as u32)
                .unwrap_or(gtk::INVALID_LIST_POSITION),
        );
        let app_icon = icon(symbol, 24);
        if let Some(icon) = current.and_then(|app| app.icon()) {
            app_icon.set_from_gicon(&icon);
        }
        drop.add_prefix(&app_icon);
        combo_enable_search(&drop, true);
        let weak = Rc::downgrade(app);
        drop.connect_selected_notify(move |drop| {
            if let Some(info) = choices.get(drop.selected() as usize) {
                if let Some(icon) = info.icon() {
                    app_icon.set_from_gicon(&icon);
                } else {
                    app_icon.set_icon_name(Some(symbol));
                }
                for mime in &types {
                    if let Err(error) = info.set_as_default_for_type(mime) {
                        if let Some(app) = weak.upgrade() {
                            app.error(error.message());
                        }
                        break;
                    }
                }
            }
        });
    }
    subpage(
        app,
        &group(parent, ""),
        "Other file types",
        "Choose an application by MIME type",
        "application-x-executable-symbolic",
        other_types,
    );
}
fn other_types(app: &Rc<App>, parent: &gtk::Box) {
    let mime = entry(parent, "Another MIME type", "");
    parent.append(&description("Enter a MIME type such as text/markdown."));
    let choose = gtk::Button::with_label(&crate::widgets::tr("Choose application…"));
    let weak = Rc::downgrade(app);
    choose.connect_clicked(move |_| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let content = field_text(&mime);
        if content.is_empty() || !content.contains('/') || content.chars().any(char::is_whitespace)
        {
            app.error("Enter a MIME type such as text/markdown");
            return;
        }
        let (window, parent) = dialog(&app, "Choose default application");
        let choices = gio::AppInfo::all()
            .into_iter()
            .filter(|a| a.should_show())
            .collect::<Vec<_>>();
        let names = choices
            .iter()
            .map(|a| a.display_name().to_string())
            .collect::<Vec<_>>();
        let refs = names.iter().map(String::as_str).collect::<Vec<_>>();
        let select = combo_row(&parent, "Application", &refs, 0);
        combo_enable_search(&select, true);
        let save = gtk::Button::with_label(&crate::widgets::tr("Use this application"));
        let weak = Rc::downgrade(&app);
        let mime = content.to_string();
        save.connect_clicked(move |_| {
            if let Some(info) = choices.get(select.selected() as usize) {
                if let Err(error) = info.set_as_default_for_type(&mime) {
                    if let Some(app) = weak.upgrade() {
                        app.error(error.message());
                    }
                }
            }
        });
        parent.append(&save);
        window.present();
    });
    parent.append(&choose);
}
pub fn datetime(app: &Rc<App>, parent: &gtk::Box) {
    let clock = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let time = gtk::Label::new(None);
    time.add_css_class("title-1");
    let date = description("");
    date.set_xalign(0.5);
    clock.append(&time);
    clock.append(&date);
    clock.set_margin_top(12);
    parent.append(&clock);
    let (a, b) = (time.downgrade(), date.downgrade());
    let update = Rc::new(move |zone: &str| {
        let (Some(time), Some(date)) = (a.upgrade(), b.upgrade()) else {
            return;
        };
        if let Ok(now) = glib::DateTime::now_utc() {
            let tz =
                glib::TimeZone::from_identifier(Some(zone)).unwrap_or_else(glib::TimeZone::local);
            if let Ok(local) = now.to_timezone(&tz) {
                if let Ok(t) = local.format("%H:%M") {
                    time.set_label(
                        &uflinux_locale::format::wall_time(
                            local.to_unix(),
                            local.utc_offset().as_microseconds(),
                            0,
                        )
                        .unwrap_or_else(|| t.into()),
                    );
                }
                if let Ok(d) = local.format("%A, %e %B %Y · %Z") {
                    date.set_label(
                        &uflinux_locale::format::wall_time(
                            local.to_unix(),
                            local.utc_offset().as_microseconds(),
                            2,
                        )
                        .map(|s| format!("{s} · {}", local.timezone_abbreviation()))
                        .unwrap_or_else(|| d.into()),
                    );
                }
            }
        }
    });
    let tz = Rc::new(RefCell::new(String::new()));
    let (zone, tick) = (tz.clone(), update.clone());
    // Align the first tick with the next minute rather than keeping the
    // displayed clock up to 59 seconds behind the desktop clock.
    let next = 60_000 - (glib::real_time() / 1000).rem_euclid(60_000);
    let timer = Rc::new(std::cell::Cell::new(None));
    let source = timer.clone();
    timer.set(Some(glib::timeout_add_local_once(
        std::time::Duration::from_millis(next as u64),
        move || {
            tick(&zone.borrow());
            source.set(Some(glib::timeout_add_seconds_local(60, move || {
                tick(&zone.borrow());
                glib::ControlFlow::Continue
            })));
        },
    )));
    clock.connect_destroy(move |_| {
        if let Some(source) = timer.take() {
            source.remove();
        }
    });
    let settings = group(parent, "");
    let sync = info("Synchronization", "", "view-refresh-symbolic");
    let target = sync.downgrade();
    app.bind_for(Surface::Full, &sync, move |s| {
        if let Some(row) = target.upgrade() {
            if *tz.borrow() != s.datetime.timezone || tz.borrow().is_empty() {
                tz.replace(s.datetime.timezone.clone());
                update(&s.datetime.timezone);
            }
            highlight_icon(
                &row,
                s.datetime.time_sync_enabled
                    && s.datetime.sntp_running
                    && s.datetime.synchronized == Some(true),
            );
            row.set_subtitle(if !s.datetime.time_sync_enabled {
                "Automatic time is off"
            } else if !s.datetime.sntp_running {
                "Time service stopped"
            } else {
                match s.datetime.synchronized {
                    Some(true) => "Synchronized",
                    Some(false) => "Not synchronized yet",
                    None => "Status unknown",
                }
            });
        }
    });
    let servers = adw::ExpanderRow::builder()
        .title(tr("Time servers"))
        .build();
    let server_list = info(
        "Network and fallback servers",
        "",
        "network-server-symbolic",
    );
    servers.add_row(&server_list);
    let target = server_list.downgrade();

    app.bind_for(Surface::Full, &servers, move |s| {
        if let Some(label) = target.upgrade() {
            label.set_subtitle(&format!(
                "{}\nConnMan uses servers announced by the connected network first, then its configured fallback list.",
                if s.datetime.timeservers.is_empty() {
                    "No time server is currently configured.".to_string()
                } else {
                    s.datetime.timeservers.join(", ")
                }
            ));
        }
    });
    toggle(
        app,
        Surface::Full,
        &settings,
        "Automatic date and time",
        |s| s.datetime.time_sync_enabled,
        |enabled| Action::System {
            operation: SystemAction::SetTimeSync { enabled },
        },
    );
    settings.add(&sync);
    settings.add(&servers);
    let timezone_group = group(parent, "Time zone");
    let mut zones = vec!["UTC".to_string()];
    for line in fs::read_to_string("/usr/share/zoneinfo/zone1970.tab")
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.starts_with('#'))
    {
        if let Some(zone) = line.split('\t').nth(2) {
            zones.push(zone.to_string());
        }
    }
    zones.sort();
    zones.dedup();
    let names = zones.iter().map(String::as_str).collect::<Vec<_>>();
    let timezone = combo_row(
        &timezone_group,
        "Region / city",
        &names,
        zones
            .iter()
            .position(|z| z == &app.state.borrow().datetime.timezone)
            .unwrap_or_else(|| zones.iter().position(|z| z == "UTC").unwrap_or(0)) as u32,
    );
    // Several hundred zones: the list has to be searched, not scrolled.
    combo_enable_search(&timezone, true);
    let zone = timezone.downgrade();
    let apply = button(app, "Apply", move || Action::System {
        operation: SystemAction::SetTimezone {
            timezone: combo_text(&timezone),
        },
    });
    apply.update_property(&[gtk::accessible::Property::Label(&crate::widgets::tr("Apply time zone"))]);
    let target = apply.downgrade();
    let changed_zone = zone.clone();
    let weak = Rc::downgrade(app);
    let update = move || {
        if let (Some(row), Some(button), Some(app)) =
            (zone.upgrade(), target.upgrade(), weak.upgrade())
        {
            let value = combo_text(&row);
            button
                .set_sensitive(!value.is_empty() && value != app.state.borrow().datetime.timezone);
        }
    };
    let changed = update.clone();
    if let Some(row) = changed_zone.upgrade() {
        row.connect_selected_notify(move |_| changed());
    }
    app.bind_for(Surface::Full, &apply, move |_| update());
    timezone_group.set_header_suffix(Some(&apply));
    let manual = group(parent, "");
    subpage(
        app,
        &manual,
        "Manual date and time",
        "Choose a date and enter the local time",
        "x-office-calendar-symbolic",
        manual_time,
    );
    let refresh = button(app, "Refresh clock status", || Action::RefreshPage {
        page: "datetime".into(),
    });
    refresh.set_halign(gtk::Align::Center);
    parent.append(&refresh);
}

fn manual_time(app: &Rc<App>, parent: &gtk::Box) {
    parent.append(&description("Disable automatic time before changing the clock. The selected date and time use the system timezone. The hardware clock remains in UTC."));
    let calendar = gtk::Calendar::new();
    parent.append(&calendar);
    let time = group(parent, "Local time");
    let hour = gtk::SpinButton::with_range(0., 23., 1.);
    let minute = gtk::SpinButton::with_range(0., 59., 1.);
    let second = gtk::SpinButton::with_range(0., 59., 1.);
    if let Ok(now) = glib::DateTime::now_local() {
        hour.set_value(now.hour() as f64);
        minute.set_value(now.minute() as f64);
        second.set_value(now.second() as f64);
    }
    for (name, control) in [("Hour", &hour), ("Minute", &minute), ("Second", &second)] {
        time.add(&row(name, control));
    }
    let save = gtk::Button::with_label(&crate::widgets::tr("Set date and time"));
    let weak = Rc::downgrade(app);
    save.connect_clicked(move |button| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let date = calendar.date();
        let zone = glib::TimeZone::from_identifier(Some(&app.state.borrow().datetime.timezone));
        let result = zone.ok_or("Invalid timezone").and_then(|zone| {
            glib::DateTime::new(
                &zone,
                date.year(),
                date.month(),
                date.day_of_month(),
                hour.value_as_int(),
                minute.value_as_int(),
                second.value(),
            )
            .map_err(|_| "Invalid date or local time")
        });
        match result {
            Ok(date) => app.execute(
                Action::System {
                    operation: SystemAction::SetTime {
                        utc_seconds: date.to_unix(),
                    },
                },
                Some(button.clone().upcast()),
            ),
            Err(error) => app.error(error),
        }
    });
    let target = save.downgrade();
    app.bind_for(Surface::Full, &save, move |s| {
        if let Some(button) = target.upgrade() {
            button.set_sensitive(!s.datetime.time_sync_enabled);
        }
    });
    parent.append(&save);
    primary(&save);
}
const BACKGROUNDS: &str = "/usr/share/backgrounds/uflinux";
const WALLPAPER_FITS: [(&str, &str); 5] = [
    ("fill", "Fill (crop)"),
    ("fit", "Fit"),
    ("stretch", "Stretch"),
    ("center", "Center"),
    ("tile", "Tile"),
];

pub fn appearance(app: &Rc<App>, parent: &gtk::Box) {
    use settings_core::theme;

    let style = group(parent, "Style");
    let styles = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    styles.set_homogeneous(true);
    style.add(&styles);
    let dark = gtk::ToggleButton::new();
    let light = gtk::ToggleButton::new();
    light.set_group(Some(&dark));
    let settings = theme::settings();
    let mut desktops = Vec::new();
    let swatch_color = Rc::new(RefCell::new(String::new()));
    for (button, label, value, css) in [
        (&dark, "Dark", theme::DARK, "appearance-dark"),
        (&light, "Light", theme::LIGHT, "appearance-light"),
    ] {
        let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let sample = gtk::Box::new(gtk::Orientation::Vertical, 6);
        sample.add_css_class("appearance-sample");
        sample.add_css_class(css);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        header.add_css_class("appearance-sample-header");
        sample.append(&header);
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        for class in ["appearance-sample-sidebar", "appearance-sample-content"] {
            let pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
            pane.add_css_class(class);
            pane.set_hexpand(class == "appearance-sample-content");
            content.append(&pane);
        }
        sample.append(&content);
        let desktop = gtk::Overlay::new();
        desktop.set_overflow(gtk::Overflow::Hidden);
        desktop.add_css_class("sample-desktop");
        let backdrop = gtk::DrawingArea::builder().content_height(122).build();
        let fill = swatch_color.clone();
        backdrop.set_draw_func(move |_, cr, _, _| {
            if let Ok(color) = gtk::gdk::RGBA::parse(fill.borrow().as_str()) {
                cr.set_source_rgb(
                    color.red().into(),
                    color.green().into(),
                    color.blue().into(),
                );
                let _ = cr.paint();
            }
        });
        desktop.set_child(Some(&backdrop));
        let image = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Cover)
            .can_shrink(true)
            .build();
        desktop.add_overlay(&image);
        desktops.push((image.downgrade(), backdrop.downgrade()));
        sample.set_halign(gtk::Align::Center);
        sample.set_valign(gtk::Align::Center);
        desktop.add_overlay(&sample);
        card.append(&desktop);
        card.append(&gtk::Label::new(Some(&tr(label))));
        button.set_child(Some(&card));
        button.add_css_class("appearance-style-option");
        button.update_property(&[gtk::accessible::Property::Label(&tr(label))]);
        button.set_sensitive(settings.as_ref().is_some_and(|s| s.is_writable(theme::KEY)));
        styles.append(button);
        let weak = Rc::downgrade(app);
        let settings = settings.clone();
        button.connect_clicked(move |button| {
            let Some(settings) = &settings else { return };
            if !button.is_active() {
                button.set_active(true);
            }
            if theme::effective(Some(settings)) != value
                && let Err(error) = settings.set_string(theme::KEY, value)
            {
                if let Some(app) = weak.upgrade() {
                    app.error(&error.to_string());
                }
            }
        });
    }
    let buttons = (dark.downgrade(), light.downgrade());
    let update = move |settings: Option<&gio::Settings>| {
        let button = if theme::effective(settings) == theme::LIGHT {
            buttons.1.upgrade()
        } else {
            buttons.0.upgrade()
        };
        if let Some(button) = button {
            button.set_active(true);
        }
    };
    if let Some(settings) = settings {
        let refresh = update.clone();
        let signal = std::cell::Cell::new(Some(settings.connect_changed(
            Some(theme::KEY),
            move |settings, _| {
                refresh(Some(settings));
            },
        )));
        update(Some(&settings));
        styles.connect_destroy(move |_| {
            if let Some(signal) = signal.take() {
                settings.disconnect(signal);
            }
        });
    } else {
        update(None);
    }

    let preview_group = group(parent, "");
    let weak = Rc::downgrade(app);
    toggle(
        app,
        Surface::Full,
        &preview_group,
        "Window previews",
        |s| s.appearance.window_previews,
        move |enabled| {
            let mut appearance = weak
                .upgrade()
                .map(|app| app.appearance())
                .unwrap_or_default();
            appearance.window_previews = enabled;
            Action::SetAppearance { appearance }
        },
    );
    preview_group.set_description(Some(&crate::widgets::tr("Show thumbnails on the taskbar and in Alt+Tab.")));
    let background = group(parent, "Background");
    let displays = Rc::new(RefCell::new(vec!["*".to_string()]));
    let names = gtk::StringList::new(&[&tr("All displays")]);
    let output = adw::ComboRow::builder()
        .title(tr("Display"))
        .model(&names)
        .build();
    background.add(&output);
    let target_output = output.downgrade();
    let display_ids = displays.clone();
    app.bind_for(Surface::Full, &output, move |state| {
        let ids = std::iter::once("*".to_string())
            .chain(state.displays.outputs.iter().map(|o| o.name.clone()))
            .collect::<Vec<_>>();
        let mut previous = display_ids.borrow_mut();
        if *previous == ids {
            return;
        }
        let Some(output) = target_output.upgrade() else {
            return;
        };
        let current = previous.get(output.selected() as usize);
        let index = current
            .and_then(|id| ids.iter().position(|item| item == id))
            .unwrap_or(0);
        *previous = ids;
        let labels = previous[1..].to_vec();
        drop(previous);
        let labels = labels.iter().map(String::as_str).collect::<Vec<_>>();
        names.splice(1, names.n_items().saturating_sub(1), &labels);
        output.set_selected(index as u32);
    });
    let target = {
        let displays = displays.clone();
        let output = output.downgrade();
        move || {
            output
                .upgrade()
                .and_then(|output| displays.borrow().get(output.selected() as usize).cloned())
                .unwrap_or_else(|| "*".into())
        }
    };
    let fit = choose(&background, "Fit", &WALLPAPER_FITS, "fill");
    let gallery = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .column_spacing(8)
        .row_spacing(8)
        .min_children_per_line(1)
        .max_children_per_line(3)
        .homogeneous(true)
        .build();
    parent.append(&gallery);
    let mut tiles = Vec::new();
    for (file, label) in [
        ("Dark_Ivy", "Dark Ivy"),
        ("ColdWarm", "Cold Warm"),
        ("Endless-shapes", "Endless Shapes"),
        ("Road", "Road"),
        ("Symbolics-1", "Symbolics 1"),
        ("Symbolics-2", "Symbolics 2"),
    ] {
        let file = format!("{BACKGROUNDS}/{file}.jpg");
        let tile = gtk::Button::new();
        let (preview, picture) = wallpaper_picture();
        let check = icon("object-select-symbolic", 16);
        check.add_css_class("checkmark");
        check.set_halign(gtk::Align::End);
        check.set_valign(gtk::Align::End);
        preview.add_overlay(&check);
        tile.set_child(Some(&preview));
        tile.add_css_class("flat");
        tile.add_css_class("gallery-tile");
        tile.set_tooltip_text(Some(label));
        tile.update_property(&[gtk::accessible::Property::Label(label)]);
        gallery.insert(&tile, -1);
        load_thumbnail(file.clone(), &picture);
        let weak = Rc::downgrade(app);
        let (target, fit, file_for_click) = (target.clone(), fit.clone(), file.clone());
        tile.connect_clicked(move |button| {
            if let Some(app) = weak.upgrade() {
                save_wallpaper(
                    &app,
                    target(),
                    file_for_click.clone(),
                    WALLPAPER_FITS[fit.selected().min(4) as usize].0,
                    Some(button.clone().upcast()),
                );
            }
        });
        tiles.push((
            file,
            tile.downgrade(),
            check.downgrade(),
            picture.downgrade(),
        ));
    }

    let (current_preview, current_image) = wallpaper_picture();
    let current = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    current.append(&current_preview);
    let current_name = description("");
    current.append(&current_name);
    parent.append(&current);
    let controls = actions();
    parent.append(&controls);
    let import = gtk::Button::with_label(&tr("Add Picture…"));
    controls.append(&import);
    let weak = Rc::downgrade(app);
    let (pick_target, pick_fit) = (target.clone(), fit.clone());
    import.connect_clicked(move |_| {
        let (Some(app), target, fit) = (
            weak.upgrade(),
            pick_target(),
            WALLPAPER_FITS[pick_fit.selected().min(4) as usize].0,
        ) else {
            return;
        };
        glib::spawn_future_local(async move {
            let dialog = gtk::FileDialog::builder()
                .title(tr("Choose wallpaper"))
                .build();
            let filter = gtk::FileFilter::new();
            for mime in ["image/png", "image/jpeg", "image/webp", "image/svg+xml"] {
                filter.add_mime_type(mime);
            }
            dialog.set_default_filter(Some(&filter));
            dialog.set_initial_folder(Some(&gio::File::for_path(BACKGROUNDS)));
            let Ok(file) = dialog.open_future(app.parent().as_ref()).await else {
                return;
            };
            let Some(path) = file
                .path()
                .and_then(|path| path.into_os_string().into_string().ok())
            else {
                app.error("Choose a local image with a readable file name");
                return;
            };
            save_wallpaper(&app, target, path, fit, None);
        });
    });
    let swatch = gtk::DrawingArea::builder()
        .content_width(26)
        .content_height(22)
        .build();

    let value = swatch_color.clone();
    swatch.set_draw_func(move |_, cr, width, height| {
        if let Ok(color) = gtk::gdk::RGBA::parse(value.borrow().as_str()) {
            cr.set_source_rgb(
                color.red().into(),
                color.green().into(),
                color.blue().into(),
            );
            cr.rectangle(0., 0., width.into(), height.into());
            let _ = cr.fill();
        }
    });
    let contents = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    contents.append(&swatch);
    contents.append(&gtk::Label::new(Some(&tr("Solid Color…"))));
    let solid = gtk::Button::builder().child(&contents).build();
    controls.append(&solid);
    let weak = Rc::downgrade(app);
    let (pick_target, value) = (target.clone(), swatch_color.clone());
    solid.connect_clicked(move |_| {
        let Some(app) = weak.upgrade() else { return };
        let output = pick_target();
        let rgba = gtk::gdk::RGBA::parse(value.borrow().as_str()).ok();
        glib::spawn_future_local(async move {
            let dialog = gtk::ColorDialog::builder()
                .title(tr("Solid Color"))
                .with_alpha(false)
                .build();
            let Ok(color) = dialog
                .choose_rgba_future(app.parent().as_ref(), rgba.as_ref())
                .await
            else {
                return;
            };
            let [r, g, b] = [color.red(), color.green(), color.blue()]
                .map(|channel| (channel * 255.).round() as u8);
            let mut appearance = app.appearance();
            appearance
                .solid_backgrounds
                .insert(output.clone(), format!("#{r:02x}{g:02x}{b:02x}"));
            appearance
                .wallpapers
                .retain(|wallpaper| wallpaper.output != output);
            app.execute(Action::SetAppearance { appearance }, None);
        });
    });
    let weak = Rc::downgrade(app);
    let restore_target = target.clone();
    controls.append(&button(app, "Restore default wallpaper", move || {
        let mut appearance = weak
            .upgrade()
            .map(|app| app.appearance())
            .unwrap_or_default();
        let output = restore_target();
        if output == "*" {
            let defaults = Appearance::default();
            appearance.wallpapers = defaults.wallpapers;
            appearance.color = defaults.color;
            appearance.solid_backgrounds.clear();
        } else {
            appearance
                .wallpapers
                .retain(|wallpaper| wallpaper.output != output);
            appearance.solid_backgrounds.remove(&output);
        }
        Action::SetAppearance { appearance }
    }));

    let syncing = Rc::new(std::cell::Cell::new(false));
    let selected_file = Rc::new(RefCell::new(String::new()));
    // Share the selected tile's small texture between both style samples.
    // Rebind on display or wallpaper changes, including in-flight loads.
    let bindings = RefCell::new(Vec::<glib::Binding>::new());
    let refresh = {
        let (fit, target, syncing, selected_file) = (
            fit.downgrade(),
            target.clone(),
            syncing.clone(),
            selected_file.clone(),
        );
        let (current, picture, name, swatch) = (
            current.downgrade(),
            current_image.downgrade(),
            current_name.downgrade(),
            swatch.downgrade(),
        );
        Rc::new(move |appearance: &Appearance| {
            let (Some(fit), Some(current), Some(picture), Some(name), Some(swatch)) = (
                fit.upgrade(),
                current.upgrade(),
                picture.upgrade(),
                name.upgrade(),
                swatch.upgrade(),
            ) else {
                return;
            };
            let output = target();
            let (wallpaper, color) = appearance.background(&output);
            if swatch_color.borrow().as_str() != color {
                swatch_color.replace(color.to_owned());
                swatch.queue_draw();
                for (_, backdrop) in &desktops {
                    if let Some(area) = backdrop.upgrade() {
                        area.queue_draw();
                    }
                }
            }
            let file = wallpaper.map_or("", |entry| entry.file.as_str());
            for (path, tile, check, _) in &tiles {
                if let Some(check) = check.upgrade() {
                    check.set_visible(path == file);
                }
                if let Some(tile) = tile.upgrade() {
                    if path == file {
                        tile.add_css_class("selected");
                    } else {
                        tile.remove_css_class("selected");
                    }
                }
            }
            let selected = tiles
                .iter()
                .find(|(path, ..)| path == file)
                .and_then(|tile| tile.3.upgrade());
            current.set_visible(wallpaper.is_some() && selected.is_none());
            if selected_file.borrow().as_str() != file {
                selected_file.replace(file.into());
                for binding in bindings.borrow_mut().drain(..) {
                    binding.unbind();
                }
                let source = selected.as_ref().unwrap_or(&picture);
                for (preview, _) in &desktops {
                    if let Some(preview) = preview.upgrade() {
                        bindings.borrow_mut().push(
                            source
                                .bind_property("paintable", &preview, "paintable")
                                .sync_create()
                                .build(),
                        );
                    }
                }
                picture.set_paintable(Option::<&gtk::gdk::Paintable>::None);
                picture.set_tooltip_text(Some(file));
                name.set_text(
                    std::path::Path::new(file)
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or(""),
                );
                if !file.is_empty() && current.is_visible() {
                    load_thumbnail(file.to_owned(), &picture);
                }
            }
            syncing.set(true);
            fit.set_sensitive(wallpaper.is_some());
            fit.set_selected(
                wallpaper
                    .and_then(|entry| WALLPAPER_FITS.iter().position(|(id, _)| *id == entry.fit))
                    .unwrap_or(0) as u32,
            );
            syncing.set(false);
        })
    };
    let repaint = refresh.clone();
    app.bind_for(Surface::Full, &gallery, move |state| {
        repaint(&state.appearance)
    });
    let weak = Rc::downgrade(app);
    output.connect_selected_notify(move |_| {
        if let Some(app) = weak.upgrade() {
            refresh(&app.appearance());
        }
    });
    let weak = Rc::downgrade(app);
    fit.connect_selected_notify(move |fit| {
        if !syncing.get()
            && let Some(app) = weak.upgrade()
        {
            let file = selected_file.borrow().clone();
            if !file.is_empty() {
                save_wallpaper(
                    &app,
                    target(),
                    file,
                    WALLPAPER_FITS[fit.selected().min(4) as usize].0,
                    None,
                );
            }
        }
    });
}

fn wallpaper_picture() -> (gtk::Overlay, gtk::Picture) {
    let picture = gtk::Picture::builder()
        .width_request(136)
        .height_request(102)
        .content_fit(gtk::ContentFit::Cover)
        .can_shrink(true)
        .overflow(gtk::Overflow::Hidden)
        .build();
    let preview = gtk::Overlay::new();
    preview.set_child(Some(&picture));
    let missing = icon("image-missing-symbolic", 24);
    missing.add_css_class("dim-label");
    missing.set_halign(gtk::Align::Center);
    missing.set_valign(gtk::Align::Center);
    missing.set_can_target(false);
    preview.add_overlay(&missing);
    picture.connect_paintable_notify(move |picture| {
        missing.set_visible(picture.paintable().is_none());
    });
    (preview, picture)
}

fn load_thumbnail(file: String, picture: &gtk::Picture) {
    picture.set_tooltip_text(Some(&file));
    let requested = file.clone();
    let picture = picture.downgrade();
    glib::spawn_future_local(async move {
        let texture =
            gio::spawn_blocking(move || decode_thumbnail(std::path::Path::new(&file))).await;
        if let Some(picture) = picture.upgrade()
            && picture.tooltip_text().as_deref() == Some(requested.as_str())
            && let Ok(Some(texture)) = texture
        {
            picture.set_paintable(Some(&texture));
        }
    });
}

fn decode_thumbnail(path: &std::path::Path) -> Option<gtk::gdk::MemoryTexture> {
    use gdk_pixbuf::Pixbuf;
    use gtk::gdk::{MemoryFormat, MemoryTexture, Texture, TextureDownloader};
    use settings_core::image::{ImageDimensions, probe_file};

    const WIDTH: i32 = 176;
    const HEIGHT: i32 = 99;
    const MAX_PIXELS: i64 = 16_777_216;
    // Keep the full-size path for applying the wallpaper. Only the six
    // bundled wallpapers have package-provided gallery images.
    let backgrounds = std::path::Path::new(BACKGROUNDS);
    let preview = path
        .parent()
        .filter(|parent| *parent == backgrounds)
        .and_then(|_| path.file_name())
        .map(|name| backgrounds.join("previews").join(name))
        .filter(|file| file.is_file());
    let path = preview.as_deref().unwrap_or(path);
    let info = fs::metadata(path).ok()?;
    if !info.is_file() || info.len() > 32 * 1024 * 1024 {
        return None;
    }
    let dimensions = probe_file(path).ok();
    let (width, height) = match dimensions {
        Some(ImageDimensions::Pixels { width, height }) => (i64::from(width), i64::from(height)),
        _ => {
            let (_, width, height) = Pixbuf::file_info(path)?;
            (i64::from(width), i64::from(height))
        }
    };
    if width <= 0 || height <= 0 || width.saturating_mul(height) > MAX_PIXELS {
        return None;
    }
    let thumbnail = Pixbuf::from_file_at_scale(path, WIDTH, HEIGHT, true)
        .ok()
        .or_else(|| {
            // GDK can decode JPEG and PNG when GdkPixbuf's loader is unavailable.
            let texture = Texture::from_filename(path).ok()?;
            let (width, height) = (texture.width(), texture.height());
            if width <= 0 || height <= 0 || i64::from(width) * i64::from(height) > MAX_PIXELS {
                return None;
            }
            let mut downloader = TextureDownloader::new(&texture);
            downloader.set_format(MemoryFormat::R8g8b8a8);
            let (pixels, stride) = downloader.download_bytes();
            let image = Pixbuf::from_bytes(
                &pixels,
                gdk_pixbuf::Colorspace::Rgb,
                true,
                8,
                width,
                height,
                stride as i32,
            );
            let scale =
                (f64::from(WIDTH) / f64::from(width)).min(f64::from(HEIGHT) / f64::from(height));
            let scaled = |size| (f64::from(size) * scale).round().max(1.) as i32;
            image.scale_simple(
                scaled(width),
                scaled(height),
                gdk_pixbuf::InterpType::Bilinear,
            )
        })?;
    let format = if thumbnail.has_alpha() {
        MemoryFormat::R8g8b8a8
    } else {
        MemoryFormat::R8g8b8
    };
    Some(MemoryTexture::new(
        thumbnail.width(),
        thumbnail.height(),
        format,
        &thumbnail.read_pixel_bytes(),
        thumbnail.rowstride() as usize,
    ))
}

fn save_wallpaper(
    app: &Rc<App>,
    output: String,
    file: String,
    fit: &str,
    button: Option<gtk::Widget>,
) {
    let mut appearance = app.appearance();
    appearance.solid_backgrounds.remove(&output);
    appearance
        .wallpapers
        .retain(|wallpaper| wallpaper.output != output);
    appearance.wallpapers.push(Wallpaper {
        output,
        file,
        fit: fit.into(),
    });
    app.execute(Action::SetAppearance { appearance }, button);
}

pub fn about(app: &Rc<App>, parent: &gtk::Box) {
    let logo = icon("uflinux", 86);
    logo.set_margin_top(8);
    parent.append(&logo);
    let version = gtk::Label::new(None);
    version.add_css_class("title-1");
    parent.append(&version);
    let hardware = group(parent, "Hardware");
    let system = group(parent, "Software");
    let graphics = group(parent, "Graphics");
    let clipboard = Rc::new(RefCell::new(String::new()));
    let report = clipboard.clone();
    let heading = version.downgrade();
    let groups = [
        hardware.downgrade(),
        system.downgrade(),
        graphics.downgrade(),
    ];
    let rows = RefCell::new(std::collections::BTreeMap::<String, adw::ActionRow>::new());
    app.bind_for(Surface::Full, parent, move |s| {
        let Some(version) = heading.upgrade() else {
            return;
        };
        version.set_text(s.about.get("PRETTY_NAME").map_or("UFlinux", String::as_str));
        let mut lines = Vec::new();
        let mut rows = rows.borrow_mut();
        let mut values = s.about.clone();
        values.insert("Renderer".into(), s.displays.renderer.clone());
        values.insert(
            "Displays".into(),
            s.displays
                .outputs
                .iter()
                .map(|o| {
                    format!("{} {} {}", o.name, o.make, o.model)
                        .trim()
                        .to_owned()
                })
                .collect::<Vec<_>>()
                .join(", "),
        );
        for (key, row) in rows.iter() {
            row.set_visible(values.contains_key(key));
        }
        for (key, mut value) in values {
            let (idx, title, symbol) = match key.as_str() {
                "PRETTY_NAME" => (1, "Distribution", "computer-symbolic"),
                "VERSION_ID" => (1, "Distribution version", "help-about-symbolic"),
                "MemTotal" => (0, "Installed memory", "media-flash-symbolic"),
                "MemAvailable" => (0, "Available memory", "media-flash-symbolic"),
                "Root storage" => (0, "Storage", "drive-harddisk-symbolic"),
                "Architecture" | "Processor" => (0, key.as_str(), "computer-symbolic"),
                "Renderer" | "Displays" => (2, key.as_str(), "video-display-symbolic"),
                _ => (1, key.as_str(), ""),
            };
            if key.starts_with("Mem")
                && let Some(n) = value
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<f64>().ok())
            {
                value = format!("{} GiB", uflinux_locale::format::number(n / 1048576., 1));
            }
            if value.is_empty() {
                value = "Unavailable".into();
            }
            lines.push(format!("{}: {value}", tr(title)));
            if key == "PRETTY_NAME" {
                continue;
            }
            let row = rows.entry(key.clone()).or_insert_with(|| {
                let row = info(title, "", symbol);
                row.set_subtitle_selectable(true);
                if let Some(group) = groups[idx].upgrade() {
                    group.add(&row);
                }
                row
            });
            row.set_subtitle(&value);
        }
        report.replace(lines.join("\n"));
    });
    let controls = actions();
    controls.set_halign(gtk::Align::Center);
    let copy = gtk::Button::with_label(&crate::widgets::tr("Copy system information"));
    let weak = Rc::downgrade(app);
    copy.connect_clicked(move |b| {
        b.clipboard().set_text(&clipboard.borrow());
        if let Some(app) = weak.upgrade() {
            app.toast("System information copied");
        }
    });
    controls.append(&copy);
    controls.append(&button(app, "Refresh system information", || {
        Action::RefreshPage {
            page: "about".into(),
        }
    }));
    parent.append(&controls);
}
