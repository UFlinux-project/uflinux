use super::*;
use settings_core::theme::{self, Choice, Color, Family, Policy, Preferences, Surface as Layer};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;

const SWATCHES: [&str; 9] = [
    mark("Blue"),
    mark("Teal"),
    mark("Green"),
    mark("Yellow"),
    mark("Orange"),
    mark("Red"),
    mark("Pink"),
    mark("Purple"),
    mark("Slate"),
];

fn library_path() -> PathBuf {
    files::config_dir().join("themes.json")
}
fn library() -> Result<Vec<Family>> {
    if !library_path().exists() {
        return Ok(vec![]);
    }
    let list: Vec<Family> = theme::read(&library_path(), 1048576)?;
    for item in &list {
        item.validate()?
    }
    Ok(list)
}

fn apply(app: &Rc<App>, next: Preferences) {
    let before = app.state.borrow().theme.clone();
    if before == next {
        return;
    }
    app.execute_with_completion(Action::SetTheme { theme: next }, None, move |app, ok| {
        if !ok {
            return;
        }
        if let Some(overlay) = crate::widgets::toast_overlay(None) {
            let t = adw::Toast::builder()
                .title(tr(
                    "Theme applied. Reopen apps and the browser to refresh colors.",
                ))
                .button_label(tr("Undo"))
                .timeout(6)
                .build();
            let weak = Rc::downgrade(app);
            t.connect_button_clicked(move |_| {
                if let Some(app) = weak.upgrade() {
                    app.execute(
                        Action::SetTheme {
                            theme: before.clone(),
                        },
                        None,
                    )
                }
            });
            overlay.add_toast(t);
        }
    })
}

fn select(app: &Rc<App>, id: u8, custom: Option<Family>) {
    let mut next = app.state.borrow().theme.clone();
    next.choice.preset = id;
    next.choice.custom = custom;
    apply(app, next);
}

use crate::gallery::*;
fn refresh_custom(app: &Rc<App>, flow: &gtk::FlowBox) {
    while let Some(c) = flow.first_child() {
        flow.remove(&c)
    }
    let list = match library() {
        Ok(l) => l,
        Err(e) => {
            app.error(&e);
            return;
        }
    };
    flow.set_visible(!list.is_empty());
    let state = app.state.borrow();
    for family in list {
        let (b, area) = card(&family.name);
        preview(
            &area,
            if state.appearance.color_scheme == theme::LIGHT {
                family.light
            } else {
                family.dark
            },
        );
        b.set_active(state.theme.choice.custom.as_ref() == Some(&family));
        let weak = Rc::downgrade(app);
        b.connect_clicked(move |b| {
            if let Some(app) = weak.upgrade() {
                b.set_active(app.state.borrow().theme.choice.custom.as_ref() == Some(&family));
                select(&app, 0, Some(family.clone()))
            }
        });
        flow.insert(&b, -1);
    }
}
pub fn build(app: &Rc<App>, parent: &gtk::Box) {
    let accent = group(parent, "Accent color");
    let row = actions();
    row.set_halign(gtk::Align::Center);
    accent.add(&row);
    let weak = accent.downgrade();
    app.bind_for(Surface::Full, &accent, move |s| {
        if let Some(g) = weak.upgrade() {
            g.set_visible(s.theme.choice.stock())
        }
    });
    for (i, (name, (_, rgb))) in SWATCHES.iter().zip(theme::ACCENTS).enumerate() {
        let dot = gtk::DrawingArea::builder()
            .content_height(32)
            .content_width(32)
            .build();
        let b = gtk::ToggleButton::builder()
            .child(&dot)
            .tooltip_text(tr(name))
            .css_classes(["flat", "accent-dot"])
            .build();
        b.update_property(&[gtk::accessible::Property::Label(&tr(name))]);
        let weak = b.downgrade();
        dot.set_draw_func(move |_, c, w, h| {
            let [r, g, blue] = Color(rgb).rgb();
            c.set_source_rgb(r, g, blue);
            c.translate(w as f64 / 2., h as f64 / 2.);
            c.arc(0., 0., 13., 0., std::f64::consts::TAU);
            let _ = c.fill();
            if weak.upgrade().is_some_and(|b| b.is_active()) {
                c.set_line_width(2.5);
                c.set_source_rgb(1., 1., 1.);
                c.move_to(-6., 0.);
                c.line_to(-1., 5.);
                c.line_to(6., -5.);
                let _ = c.stroke();
            }
        });
        let weak = b.downgrade();
        app.bind_for(Surface::Full, &b, move |s| {
            if let Some(b) = weak.upgrade() {
                b.set_active(i == s.theme.choice.accent as usize)
            }
        });
        let weak = Rc::downgrade(app);
        b.connect_toggled(move |b| {
            if let Some(child) = b.child() {
                child.queue_draw()
            }
        });
        b.connect_clicked(move |b| {
            if let Some(app) = weak.upgrade() {
                b.set_active(app.state.borrow().theme.choice.accent as usize == i);
                let mut next = app.state.borrow().theme.clone();
                next.choice.accent = i as u8;
                apply(&app, next);
            }
        });
        row.append(&b);
    }
    layouts(app, parent);
    let presets = group(parent, "Themes");
    let flow = grid();
    presets.add(&flow);
    for (id, name) in theme::NAMES.iter().enumerate() {
        let (b, area) = card(name);
        let button = b.downgrade();
        let last = Cell::new(None);
        app.bind_for(Surface::Full, &b, move |s| {
            if let Some(b) = button.upgrade() {
                let choice = &s.theme.choice;
                b.set_active(choice.custom.is_none() && choice.preset as usize == id);
                let p = theme::preset(id, s.appearance.color_scheme != theme::LIGHT, choice.accent);
                if last.replace(Some(p)) != Some(p) {
                    preview(&area, p)
                }
            }
        });
        let weak = Rc::downgrade(app);
        b.connect_clicked(move |b| {
            if let Some(app) = weak.upgrade() {
                let choice = app.state.borrow().theme.choice.clone();
                b.set_active(choice.preset as usize == id && choice.custom.is_none());
                select(&app, id as u8, None)
            }
        });
        flow.insert(&b, -1);
    }
    let custom = group(parent, "Custom themes");
    let tiles = grid();
    custom.add(&tiles);
    let target = tiles.downgrade();
    let weak = Rc::downgrade(app);
    let last = RefCell::new(None);
    app.bind_for(Surface::Full, &tiles, move |s| {
        let key = (
            s.theme.choice.custom.clone(),
            s.appearance.color_scheme == theme::LIGHT,
        );
        if last.borrow().as_ref() != Some(&key) {
            last.replace(Some(key));
            if let (Some(app), Some(flow)) = (weak.upgrade(), target.upgrade()) {
                refresh_custom(&app, &flow)
            }
        }
    });
    let tools = actions();
    for (i, text) in [
        mark("Duplicate"),
        mark("Edit"),
        mark("Import…"),
        mark("Export…"),
        mark("Delete"),
    ]
    .iter()
    .enumerate()
    {
        let b = gtk::Button::with_label(&tr(text));
        if i == 0 {
            let weak = b.downgrade();
            app.bind_for(Surface::Full, &b, move |s| {
                if let Some(b) = weak.upgrade() {
                    b.set_label(&if s.theme.choice.custom.is_some() {
                        tr("Duplicate")
                    } else {
                        tr("Create theme")
                    });
                }
            });
        }
        if i == 1 || i == 4 {
            let weak = b.downgrade();
            app.bind_for(Surface::Full, &b, move |s| {
                if let Some(b) = weak.upgrade() {
                    b.set_visible(s.theme.choice.custom.is_some())
                }
            });
        }
        let weak = Rc::downgrade(app);
        let target = tiles.downgrade();
        b.connect_clicked(move |_| {
            let (Some(app), Some(flow)) = (weak.upgrade(), target.upgrade()) else {
                return;
            };
            let choice = app.state.borrow().theme.choice.clone();
            let mut family = choice.custom.clone().unwrap_or_else(|| Family {
                version: 1,
                base: choice.base(),
                policy: choice.policy(),
                name: format!("{} {}", theme::NAMES[choice.preset as usize], tr("Copy")),
                light: choice.palette(false),
                dark: choice.palette(true),
            });
            match i {
                0 => {
                    if choice.custom.is_some() {
                        family.name.push_str(&format!(" {}", tr("Copy")))
                    }
                    editor(&app, &flow, family, false)
                }
                1 => editor(&app, &flow, family, true),
                2 | 3 => transfer(app, flow, if i == 3 { Some(family) } else { None }),
                _ => delete(&app, &flow, family),
            }
        });
        tools.append(&b);
    }
    custom.add(&tools);
    let options = group(parent, NO_TEXT);
    let weak = Rc::downgrade(app);
    let effect = toggle_with_icon(
        app,
        Surface::Full,
        &options,
        mark("Blur and transparency"),
        "",
        false,
        |s| {
            s.theme
                .choice
                .transparent(s.glass_available && !s.high_contrast)
        },
        move |value| {
            let mut theme = weak.upgrade().unwrap().state.borrow().theme.clone();
            theme.choice.blur = value;
            Action::SetTheme { theme }
        },
    );
    let weak = effect.downgrade();
    app.bind_for(Surface::Full, &effect, move |s| {
        if let Some(e) = weak.upgrade() {
            let policy = s.theme.choice.policy();
            e.set_sensitive(policy == Policy::Follow && s.glass_available && !s.high_contrast);
            e.set_subtitle(&if s.high_contrast {
                tr("High contrast temporarily disables custom colors and blur.")
            } else if policy == Policy::Off {
                tr("This theme always uses solid backgrounds.")
            } else if s.glass_available && policy == Policy::On {
                tr("This theme always uses transparency.")
            } else if s.glass_available {
                tr("Soften the background behind panels and supported controls.")
            } else {
                tr("Solid backgrounds are used until hardware blur is available.")
            });
        }
    });
    for (i, title) in [mark("Flatpak themes"), mark("Restore default theme")]
        .iter()
        .enumerate()
    {
        let row = adw::ActionRow::builder()
            .title(tr(title))
            .activatable(true)
            .build();
        row.add_suffix(&icon(
            if i == 0 {
                "go-next-symbolic"
            } else {
                "edit-undo-symbolic"
            },
            16,
        ));
        let weak = Rc::downgrade(app);
        row.connect_activated(move |_| {
            if let Some(app) = weak.upgrade() {
                if i == 0 {
                    flatpaks(&app)
                } else {
                    let mut next = app.state.borrow().theme.clone();
                    next.choice = Choice::default();
                    apply(&app, next);
                }
            }
        });
        options.add(&row);
    }
}

fn delete(app: &Rc<App>, flow: &gtk::FlowBox, family: Family) {
    let weak = flow.downgrade();
    confirm(
        app,
        mark("Delete this theme?"),
        mark("The desktop will return to the default palette."),
        mark("Delete"),
        move |app| {
            let result = library().and_then(|mut items| {
                items.retain(|v| v != &family);
                files::save_json(&library_path(), &items, 0o600)
            });
            if let Err(e) = result {
                app.error(&e);
                return;
            }
            if let Some(flow) = weak.upgrade() {
                refresh_custom(app, &flow)
            }
            let mut next = app.state.borrow().theme.clone();
            next.choice.custom = None;
            next.choice.preset = 0;
            app.execute(Action::SetTheme { theme: next }, None);
        },
    );
}

fn transfer(app: Rc<App>, flow: gtk::FlowBox, export: Option<Family>) {
    glib::spawn_future_local(async move {
        let d = gtk::FileDialog::new();
        let filter = gtk::FileFilter::new();
        filter.add_pattern("*.json");
        filter.set_name(Some(&tr("UFlinux themes")));
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        d.set_filters(Some(&filters));
        let file = if export.is_some() {
            d.set_initial_name(Some("theme.json"));
            d.save_future(app.parent().as_ref()).await
        } else {
            d.open_future(app.parent().as_ref()).await
        };
        let Ok(file) = file else { return };
        let Some(path) = file.path() else {
            app.error(mark("Choose a local file."));
            return;
        };
        if let Some(item) = export {
            if let Err(e) = files::save_json(&path, &item, 0o600) {
                app.error(&e)
            }
        } else {
            match gio::spawn_blocking(move || Family::read(&path)).await {
                Ok(Ok(item)) => editor(&app, &flow, item, false),
                Ok(Err(e)) => app.error(&e),
                Err(_) => app.error(mark("Invalid theme file")),
            }
        }
    });
}

fn editor(app: &Rc<App>, flow: &gtk::FlowBox, item: Family, editing: bool) {
    let (d, body) = dialog(app, &tr("Custom theme"));
    d.set_height(680);
    let name = adw::EntryRow::builder()
        .title(tr("Name"))
        .text(&item.name)
        .build();
    group(&body, NO_TEXT).add(&name);
    let names = gtk::StringList::new(&[]);
    for label in [mark("Follow system"), mark("Always on"), mark("Always off")] {
        names.append(&tr(label));
    }
    let policy = adw::ComboRow::builder()
        .title(tr("Transparency"))
        .model(&names)
        .selected(item.policy as u32)
        .build();
    group(&body, NO_TEXT).add(&policy);
    let modes = adw::ViewStack::builder().vhomogeneous(false).build();
    let tabs = flyout::inline_switcher(&modes);
    tabs.set_halign(gtk::Align::Center);
    body.append(&tabs);
    body.append(&modes);
    let mut variants = Vec::new();
    for (mode, label, p) in [
        ("light", mark("Light"), item.light),
        ("dark", mark("Dark"), item.dark),
    ] {
        let col = column();
        let area = sample();
        area.set_content_height(120);
        area.set_content_width(230);
        area.set_halign(gtk::Align::Center);
        preview(&area, p);
        col.append(&area);
        let rows = group(&col, NO_TEXT);
        let current = Rc::new(Cell::new(p));
        let mut fields = Vec::new();
        let swatches = Rc::new(RefCell::new(Vec::<gtk::DrawingArea>::new()));
        for (i, (label, color)) in [
            (mark("Window"), p.window),
            (mark("Text"), p.text),
            (mark("View"), p.view),
            (mark("Sidebar"), p.sidebar),
            (mark("Header bar"), p.header),
            (mark("Card"), p.card),
            (mark("Accent color"), p.accent),
        ]
        .into_iter()
        .enumerate()
        {
            let hex = String::from(color);
            let f = adw::EntryRow::builder().title(tr(label)).text(&hex).build();
            let pick = gtk::ColorDialogButton::new(Some(
                gtk::ColorDialog::builder().with_alpha(false).build(),
            ));
            pick.set_valign(gtk::Align::Center);
            pick.set_rgba(&gtk::gdk::RGBA::parse(&hex).unwrap());
            pick.update_property(&[gtk::accessible::Property::Label(&tr(label))]);
            f.add_suffix(&pick);
            let target = f.downgrade();
            pick.connect_rgba_notify(move |b| {
                if let Some(f) = target.upgrade() {
                    let c = b.rgba();
                    let [r, g, b] =
                        [c.red(), c.green(), c.blue()].map(|v| (v * 255.).round() as u8);
                    let next = format!("#{r:02x}{g:02x}{b:02x}");
                    if !f.text().eq_ignore_ascii_case(&next) {
                        f.set_text(&next)
                    }
                }
            });
            let cur = current.clone();
            let display = area.clone();
            let samples = swatches.clone();
            f.connect_changed(move |f| {
                let Ok(c) = Color::try_from(f.text().to_string()) else {
                    f.add_css_class("error");
                    return;
                };
                f.remove_css_class("error");
                let mut p = cur.get();
                *match i {
                    0 => &mut p.window,
                    1 => &mut p.text,
                    2 => &mut p.view,
                    3 => &mut p.sidebar,
                    4 => &mut p.header,
                    5 => &mut p.card,
                    _ => &mut p.accent,
                } = c;
                cur.set(p);
                preview(&display, p);
                for sample in samples.borrow().iter() {
                    sample.queue_draw();
                }
                pick.set_rgba(&gtk::gdk::RGBA::parse(f.text()).unwrap());
            });
            rows.add(&f);
            fields.push(f);
        }
        let defaults = theme::preset(item.base.into(), mode == "dark", 0);
        let mut levels = Vec::new();
        for (title, controls) in [
            (
                mark("Window transparency (%)"),
                &[
                    (Layer::Window, mark("Window background")),
                    (Layer::Content, mark("Main content")),
                    (Layer::Sidebar, mark("Sidebar transparency (%)")),
                    (Layer::Header, mark("Header bars")),
                    (Layer::Card, mark("Cards")),
                    (Layer::Dialog, mark("Dialogs")),
                    (Layer::Control, mark("Buttons and inputs")),
                ][..],
            ),
            (
                mark("Desktop transparency (%)"),
                &[
                    (Layer::Taskbar, mark("Taskbar")),
                    (Layer::Start, mark("Start menu")),
                    (Layer::Search, mark("Search")),
                    (Layer::Quick, mark("Quick settings")),
                    (Layer::Menu, mark("Menus and popovers")),
                    (Layer::Notification, mark("Notifications")),
                    (Layer::Osd, mark("Volume and brightness")),
                    (Layer::Overview, mark("Overview and snap layouts")),
                    (Layer::Login, mark("Lock and sign-in cards")),
                ][..],
            ),
        ] {
            let rows = group(&col, title);
            for &(role, title) in controls {
                let level = adw::SpinRow::with_range(0., 100., 1.);
                level.set_title(&tr(title));
                level.set_value(f64::from(p.level(role)));
                let cur = current.clone();
                let display = area.clone();
                // Keep a preview in view even when the main preview has scrolled away.
                let sample = gtk::DrawingArea::builder()
                    .content_width(30)
                    .content_height(20)
                    .valign(gtk::Align::Center)
                    .build();
                let colors = current.clone();
                sample.set_draw_func(move |_, c, w, h| {
                    let p = colors.get();
                    let color = match role {
                        Layer::Content => p.view,
                        Layer::Sidebar => p.sidebar,
                        Layer::Header => p.header,
                        Layer::Card | Layer::Control | Layer::Menu => p.card,
                        _ => p.window,
                    };
                    let (w, h) = (w as f64, h as f64);
                    let [r, g, b] = p.accent.rgb();
                    c.set_source_rgb(r, g, b);
                    let _ = c.paint();
                    c.set_source_rgb(1. - r, 1. - g, 1. - b);
                    c.rectangle(w / 2., 0., w / 2., h);
                    let _ = c.fill();
                    let [r, g, b] = color.rgb();
                    c.set_source_rgba(r, g, b, p.opacity(role));
                    let _ = c.paint();
                });
                level.add_prefix(&sample);
                swatches.borrow_mut().push(sample.clone());
                level.connect_value_notify(move |level| {
                    sample.queue_draw();
                    let mut palette = cur.get();
                    palette.set_level(role, level.value().round() as u8);
                    cur.set(palette);
                    preview(&display, palette);
                });
                rows.add(&level);
                levels.push((level, defaults.level(role)));
            }
        }
        let reset = gtk::Button::with_label(&tr("Reset transparency levels"));
        reset.connect_clicked(move |_| {
            for (level, value) in &levels {
                level.set_value(f64::from(*value));
            }
        });
        col.append(&reset);
        modes.add_titled(&col, Some(mode), &tr(label));
        variants.push((current, fields));
    }
    modes.set_visible_child_name(if app.appearance().color_scheme == theme::LIGHT {
        "light"
    } else {
        "dark"
    });
    let err = gtk::Label::builder()
        .wrap(true)
        .css_classes(["error"])
        .build();
    body.append(&err);
    let save = gtk::Button::with_label(&tr("Save and apply"));
    primary(&save);
    body.append(&save);
    let weak = Rc::downgrade(app);
    let target = flow.downgrade();
    let sheet = d.downgrade();
    save.connect_clicked(move |_| {
        let Some(app) = weak.upgrade() else { return };
        let family = Family {
            version: 1,
            base: item.base,
            policy: match policy.selected() {
                1 => Policy::On,
                2 => Policy::Off,
                _ => Policy::Follow,
            },
            name: name.text().trim().to_owned(),
            light: variants[0].0.get(),
            dark: variants[1].0.get(),
        };
        let result = (|| -> Result<()> {
            for (_, fields) in &variants {
                for f in fields {
                    Color::try_from(f.text().to_string())?;
                }
            }
            family.validate()?;
            let mut list = library()?;
            if editing {
                list.retain(|v| v.name != item.name)
            }
            if (theme::NAMES.contains(&family.name.as_str())
                && (!editing || family.name != item.name))
                || list.iter().any(|v| v.name == family.name)
            {
                return Err(mark("That theme name is already in use.").into());
            }
            if list.len() >= 256 {
                return Err(mark("The theme library is full.").into());
            }
            list.push(family.clone());
            files::save_json(&library_path(), &list, 0o600)
        })();
        if let Err(e) = result {
            err.set_label(&tr(&e));
            return;
        }
        if let Some(sheet) = sheet.upgrade() {
            sheet.close()
        }
        if let Some(flow) = target.upgrade() {
            refresh_custom(&app, &flow)
        }
        select(&app, 0, Some(family));
    });
    d.present();
}

fn flatpaks(app: &Rc<App>) {
    let (d, body) = dialog(app, &tr("Flatpak themes"));
    let all = adw::SwitchRow::builder()
        .title(tr("Apply themes to Flatpak apps"))
        .active(!app.state.borrow().theme.skip_flatpaks)
        .build();
    group(&body, NO_TEXT).add(&all);
    let list = group(&body, "Applications");
    all.bind_property("active", &list, "sensitive")
        .sync_create()
        .build();
    let weak = Rc::downgrade(app);
    let sheet = d.downgrade();
    d.present();
    glib::spawn_future_local(async move {
        let result = gio::spawn_blocking(|| {
            theme::flatpaks().map(|ids| {
                let ready = ids.is_empty() || theme::gtk3_extensions_installed();
                (ids, ready)
            })
        })
        .await;
        let Some(app) = weak.upgrade() else { return };
        let mut rows = vec![];
        match result {
            Ok(Ok((ids, ready))) => {
                if ids.is_empty() {
                    list.set_description(Some(&tr("No Flatpak apps installed.")))
                }
                if !ready {
                    list.set_description(Some(&tr(
                        "For full GTK 3 styling, install both adw-gtk3 Flatpak themes.",
                    )));
                }
                for id in ids {
                    let row = adw::SwitchRow::builder()
                        .title(&id)
                        .active(!app.state.borrow().theme.excluded.contains(&id))
                        .build();
                    list.add(&row);
                    rows.push((id, row));
                }
            }
            _ => list.set_description(Some(&tr("Could not list Flatpak apps."))),
        }
        let save = gtk::Button::with_label(&tr("Save"));
        primary(&save);
        body.append(&save);
        save.connect_clicked(move |_| {
            let Some(app) = weak.upgrade() else { return };
            let mut next = app.state.borrow().theme.clone();
            next.skip_flatpaks = !all.is_active();
            for (id, row) in &rows {
                next.excluded.retain(|v| v != id);
                if !row.is_active() {
                    next.excluded.push(id.clone())
                }
            }
            if let Some(d) = sheet.upgrade() {
                d.close()
            }
            apply(&app, next);
        });
    });
}

pub fn login_row(app: &Rc<App>, group: &Group) {
    let row = adw::ActionRow::builder()
        .title(tr("Sign-in theme"))
        .activatable(true)
        .build();
    row.add_suffix(&icon("go-next-symbolic", 16));
    group.add(&row);
    let weak = Rc::downgrade(app);
    row.connect_activated(move |_| {
        if let Some(app) = weak.upgrade() {
            login(&app)
        }
    });
}

fn login(app: &Rc<App>) {
    let (d, body) = dialog(app, &tr("Sign-in theme"));
    d.set_height(620);
    let initial = theme::Login::load();
    let mut choices = theme::NAMES
        .iter()
        .enumerate()
        .map(|(i, name)| {
            (
                name.to_string(),
                Choice {
                    preset: i as u8,
                    ..Default::default()
                },
            )
        })
        .collect::<Vec<_>>();
    let mut items = library().unwrap_or_default();
    if let Some(c) = &initial.choice.custom
        && !items.contains(c)
    {
        items.push(c.clone())
    }
    choices.extend(items.into_iter().map(|f| {
        (
            f.name.clone(),
            Choice {
                custom: Some(f),
                ..Default::default()
            },
        )
    }));
    let selected = choices
        .iter()
        .position(|(_, c)| c.preset == initial.choice.preset && c.custom == initial.choice.custom)
        .unwrap_or(0);
    let area = sample();
    area.set_content_height(126);
    area.set_content_width(240);
    area.set_halign(gtk::Align::Center);
    body.append(&area);
    let rows = group(&body, NO_TEXT);
    rows.set_description(Some(&tr("Applies to local and Moonlight sign-in for everyone. Custom colors are copied to this device.")));
    let names = gtk::StringList::new(
        &choices
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
    );
    let family = adw::ComboRow::builder()
        .title(tr("Theme"))
        .model(&names)
        .selected(selected as u32)
        .use_markup(false)
        .build();
    rows.add(&family);
    let light = adw::SwitchRow::builder()
        .title(tr("Light"))
        .active(initial.light)
        .build();
    rows.add(&light);
    let names = gtk::StringList::new(&[]);
    for label in SWATCHES {
        names.append(&tr(label))
    }
    let accent = adw::ComboRow::builder()
        .title(tr("Accent color"))
        .model(&names)
        .selected(initial.choice.accent as u32)
        .build();
    rows.add(&accent);
    let blur = adw::SwitchRow::builder()
        .title(tr("Blur and transparency"))
        .active(initial.choice.blur)
        .build();
    rows.add(&blur);
    let controls = (
        family.downgrade(),
        light.downgrade(),
        accent.downgrade(),
        blur.downgrade(),
    );
    let saved = Cell::new(initial.choice.blur);
    let read = Rc::new(move || {
        let mut choice = choices[controls.0.upgrade()?.selected() as usize].1.clone();
        let accent = controls.2.upgrade()?;
        accent.set_visible(choice.stock());
        choice.accent = accent.selected() as u8;
        let switch = controls.3.upgrade()?;
        if switch.is_sensitive() {
            saved.set(switch.is_active());
        }
        choice.blur = saved.get();
        switch.set_sensitive(choice.policy() == Policy::Follow);
        switch.set_active(choice.transparent(true));
        let light = controls.1.upgrade()?.is_active();
        preview(&area, choice.palette(!light));
        Some(theme::Login { choice, light })
    });
    read();
    for combo in [family, accent] {
        let read = read.clone();
        combo.connect_selected_notify(move |_| {
            read();
        });
    }
    let update = read.clone();
    light.connect_active_notify(move |_| {
        update();
    });
    let save = gtk::Button::with_label(&tr("Save"));
    primary(&save);
    body.append(&save);
    let weak = Rc::downgrade(app);
    let sheet = d.downgrade();
    save.connect_clicked(move |b| {
        if let (Some(app), Some(theme)) = (weak.upgrade(), read()) {
            let sheet = sheet.clone();
            app.execute_with_completion(
                Action::System {
                    operation: SystemAction::SetLoginTheme { theme },
                },
                Some(b.clone().upcast()),
                move |app, ok| {
                    if ok {
                        if let Some(d) = sheet.upgrade() {
                            d.close()
                        }
                        app.toast(mark("Sign-in theme saved"));
                    }
                },
            );
        }
    });
    d.present();
}

fn layouts(app: &Rc<App>, parent: &gtk::Box) {
    use settings_core::desktop::{Edge, Layout};
    let section = group(parent, "Desktop layout");
    let flow = grid();
    section.add(&flow);
    for layout in Layout::ALL {
        let (button, area) = card(layout.name());
        let target = button.downgrade();
        let last = Cell::new(None);
        app.bind_for(Surface::Full, &button, move |s| {
            let Some(b) = target.upgrade() else { return };
            let d = &s.appearance.desktop;
            b.set_active(d.layout == layout);
            let p = s
                .theme
                .choice
                .effective(s.high_contrast)
                .palette(s.appearance.color_scheme != theme::LIGHT);
            let key = (p, d.positions);
            if last.replace(Some(key)) != Some(key) {
                layout_preview(&area, p, layout, d.positions);
            }
        });
        let weak = Rc::downgrade(app);
        button.connect_clicked(move |b| {
            let Some(app) = weak.upgrade() else { return };
            let mut appearance = app.appearance();
            let old = appearance.desktop.layout;
            b.set_active(old == layout);
            if old == layout {
                return;
            }
            appearance.desktop.layout = layout;
            app.execute_with_completion(
                Action::SetAppearance { appearance },
                None,
                move |app, ok| {
                    if ok && let Some(overlay) = crate::widgets::toast_overlay(None) {
                        let toast = adw::Toast::builder()
                            .title(tr("Desktop layout applied"))
                            .button_label(tr("Undo"))
                            .timeout(6)
                            .build();
                        let weak = Rc::downgrade(app);
                        toast.connect_button_clicked(move |_| {
                            if let Some(app) = weak.upgrade() {
                                let mut appearance = app.appearance();
                                appearance.desktop.layout = old;
                                app.execute(Action::SetAppearance { appearance }, None);
                            }
                        });
                        overlay.add_toast(toast);
                    }
                },
            );
        });
        flow.insert(&button, -1);
    }
    let labels = [tr("Bottom"), tr("Left"), tr("Right"), tr("Top")];
    let labels = labels.iter().map(|s| s.as_str()).collect::<Vec<_>>();
    for dock in [false, true] {
        let row = adw::ComboRow::builder()
            .title(if dock {
                tr("Dock position")
            } else {
                tr("Taskbar position")
            })
            .model(&gtk::StringList::new(&labels[..if dock { 3 } else { 4 }]))
            .build();
        section.add(&row);
        let target = row.downgrade();
        let busy = Rc::new(Cell::new(false));
        let flag = busy.clone();
        app.bind_for(Surface::Full, &row, move |s| {
            if let Some(row) = target.upgrade() {
                let d = &s.appearance.desktop;
                let visible = if dock {
                    d.layout.dock()
                } else {
                    !d.layout.split()
                };
                row.set_visible(visible);
                flag.set(true);
                if visible {
                    row.set_selected(d.layout.edge(d.positions) as u32);
                }
                flag.set(false);
            }
        });
        let weak = Rc::downgrade(app);
        row.connect_selected_notify(move |row| {
            if busy.get() {
                return;
            }
            let Some(app) = weak.upgrade() else { return };
            let Some(&edge) = Edge::ALL.get(row.selected() as usize) else {
                return;
            };
            let mut appearance = app.appearance();
            let d = &mut appearance.desktop;
            let p = &mut d.positions;
            match d.layout {
                Layout::Uflinux => p.uflinux = edge,
                Layout::Eleven => p.eleven = edge,
                Layout::Gate => p.gate = edge,
                Layout::Ubuntu => p.ubuntu = edge,
                _ => return,
            }
            app.execute(Action::SetAppearance { appearance }, None);
        });
    }
    let hide = adw::SwitchRow::builder()
        .title(tr("Automatically hide dock"))
        .build();
    section.add(&hide);
    let target = hide.downgrade();
    app.bind_for(Surface::Full, &hide, move |s| {
        if let Some(h) = target.upgrade() {
            let d = &s.appearance.desktop;
            h.set_visible(d.layout.dock());
            h.set_active(d.layout.auto_hide(d.positions));
        }
    });
    let weak = Rc::downgrade(app);
    hide.connect_active_notify(move |h| {
        if let Some(app) = weak.upgrade() {
            let mut appearance = app.appearance();
            let d = &mut appearance.desktop;
            if d.layout.auto_hide(d.positions) == h.is_active() {
                return;
            }
            match d.layout {
                Layout::Gate => d.positions.gate_hide = h.is_active(),
                Layout::Ubuntu => d.positions.ubuntu_hide = h.is_active(),
                _ => return,
            }
            app.execute(Action::SetAppearance { appearance }, None);
        }
    });
    let menu = adw::SwitchRow::builder()
        .title(tr("Global menu"))
        .subtitle(tr("Show supported application menus in the top panel"))
        .build();
    section.add(&menu);
    let target = menu.downgrade();
    app.bind_for(Surface::Full, &menu, move |s| {
        if let Some(h) = target.upgrade() {
            let d = &s.appearance.desktop;
            h.set_visible(matches!(d.layout, Layout::Gate | Layout::Gnome));
            h.set_active(d.layout.global_menu(d.positions));
        }
    });
    let weak = Rc::downgrade(app);
    menu.connect_active_notify(move |h| {
        if let Some(app) = weak.upgrade() {
            let mut appearance = app.appearance();
            let d = &mut appearance.desktop;
            if d.layout.global_menu(d.positions) == h.is_active() {
                return;
            }
            match d.layout {
                Layout::Gate => d.positions.gate_global_menu = h.is_active(),
                Layout::Gnome => d.positions.gnome_global_menu = h.is_active(),
                _ => return,
            }
            app.execute(Action::SetAppearance { appearance }, None);
        }
    });
}
