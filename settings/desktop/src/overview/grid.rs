use super::*;
use std::collections::HashMap;

#[derive(Clone)]
pub(super) struct Drag {
    slot: Option<usize>,
    app: Option<String>,
}

impl Overview {
    fn folder(&self) -> Option<usize> {
        if let View::Folder(i) = self.view.get() {
            Some(i)
        } else {
            None
        }
    }

    fn change(self: &Rc<Self>, edit: impl FnOnce(&mut Library)) {
        let Some(mut updated) = self.library.borrow().clone() else {
            return;
        };
        edit(&mut updated);
        let Some(app) = self.app.upgrade() else {
            return;
        };
        app.grid_store.save(&updated, &app);
        self.landing.take();
        self.library.replace(Some(updated));
        self.paint(Transition::Crossfade, 150);
    }

    fn sync_library(&self, app: &App, mut list: Library) {
        let catalog = app.catalog.borrow();
        let Some(catalog) = catalog.as_ref() else {
            return;
        };
        let saved = list.clone();
        list.sync(
            &catalog
                .entries
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
        );
        if !saved.0.is_empty() && list != saved && !catalog.entries.is_empty() {
            app.grid_store.save(&list, app);
        }
        self.library.replace(Some(list));
    }

    // Defer the transition until the grid is ready. Swapping in a blank
    // page first would discard the slide and flash the backdrop.
    pub(super) fn grid_ready(self: &Rc<Self>, app: &App, transition: Transition, ms: u32) -> bool {
        if self.library.borrow().is_some() {
            return true;
        }
        if app.catalog.borrow().is_none() {
            return false;
        }
        if let Some(pending) = app.grid_store.pending() {
            app.grid_store.retry(app);
            self.sync_library(app, pending);
            return true;
        }
        if let Some(list) = app.grid_store.cached() {
            self.library.replace(Some(list));
            return true;
        }
        if !self.loading.replace(true) {
            let version = app.grid_store.watch();
            let weak = Rc::downgrade(self);
            glib::spawn_future_local(async move {
                let loaded = gio::spawn_blocking(storage::load).await;
                let Some(v) = weak.upgrade() else { return };
                v.loading.set(false);
                let Some(app) = v.app.upgrade() else { return };
                if !app.grid_store.current(version) {
                    // A monitor event, catalog refresh or a newer edit overtook the read.
                    if v.view.get() == View::Apps && v.entry.text().trim().is_empty() {
                        v.paint(transition, ms);
                    }
                    return;
                }
                let value =
                    loaded.unwrap_or_else(|_| Err(crate::tr("Applications could not be loaded")));
                let valid = value.is_ok();
                let list = value.unwrap_or_else(|error| {
                    app.notifications
                        .report(&crate::tr("Applications could not be loaded"), &error);
                    Library::default()
                });
                app.grid_store.loaded(&list);
                v.sync_library(&app, list);
                if valid && let Some(list) = v.library.borrow().as_ref() {
                    app.grid_store.remember(list, version);
                }
                if v.view.get() == View::Apps && v.entry.text().trim().is_empty() {
                    v.paint(transition, ms);
                }
            });
        }
        false
    }

    pub(super) fn apps(self: &Rc<Self>, app: &App, mut top: i32, bottom: i32) {
        let Some(catalog) = app.catalog.borrow().clone() else {
            return;
        };
        let by_id = catalog
            .entries
            .iter()
            .map(|a| (a.id.as_str(), a))
            .collect::<HashMap<_, _>>();
        let library = self.library.borrow();
        let Some(lib) = library.as_ref() else { return };
        let (w, h) = self.size;
        let folder = self.folder();
        let children;
        let items = if let Some(i) = folder
            && let Some(Slot::Folder { name, apps }) = lib.0.get(i)
        {
            let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
            frame.add_css_class("folder-sheet");
            let fw = (w - 36).min(840);
            self.put(&frame, (w - fw) / 2, top, fw, bottom - top);
            let name = gtk::Entry::builder()
                .text(name)
                .max_length(60)
                .halign(gtk::Align::Center)
                .build();
            name.set_tooltip_text(Some(&crate::tr("Rename folder")));
            self.focus_name.set(Some(&name));
            let weak = Rc::downgrade(self);
            let save = move |entry: &gtk::Entry| {
                let Some(v) = weak.upgrade() else { return };
                let title = entry.text().trim().to_owned();
                if title.is_empty() {
                    return;
                }
                if let Some(lib) = v.library.borrow_mut().as_mut()
                    && let Some(Slot::Folder { name, .. }) = lib.0.get_mut(i)
                    && let Some(app) = v.app.upgrade()
                {
                    if *name != title {
                        v.landing.take();
                        *name = title;
                        app.grid_store.save(lib, &app);
                    } else {
                        app.grid_store.retry(&app);
                    }
                }
            };
            let commit = save.clone();
            let weak = Rc::downgrade(self);
            name.connect_activate(move |e| {
                commit(e);
                if let Some(v) = weak.upgrade() {
                    v.focus_input();
                }
            });
            let focus = gtk::EventControllerFocus::new();
            let target = name.downgrade();
            focus.connect_leave(move |_| {
                if let Some(e) = target.upgrade() {
                    save(&e)
                }
            });
            name.add_controller(focus);
            self.put(&name, w / 2 - 110, top + 14, 220, 36);
            let back = gtk::Button::from_icon_name("go-previous-symbolic");
            back.set_tooltip_text(Some(&crate::tr("Back")));
            let weak = Rc::downgrade(self);
            back.connect_clicked(move |_| {
                if let Some(v) = weak.upgrade() {
                    v.back()
                }
            });
            self.put(&back, (w - fw) / 2 + 12, top + 12, 40, 40);
            top += 60;
            children = apps.iter().cloned().map(Slot::App).collect::<Vec<_>>();
            &children
        } else {
            &lib.0
        };
        let available = if folder.is_some() {
            (w - 64).min(790)
        } else {
            (w - 76).min(1440)
        };
        let body = (bottom - top - 44).max(86);
        let cols = (available / if h < 740 { 110 } else { 140 }).clamp(1, 8);
        let rows = (body / if h < 740 { 102 } else { 125 }).clamp(1, 4);
        let cell = (available / cols).min(body / rows + 26).min(180);
        let rh = (body / rows).min(170);
        let size = (rh - 48).min(cell - 36).clamp(32, 96);
        self.columns.set(cols as usize);
        let capacity = (cols * rows) as usize;
        let pages = items.len().div_ceil(capacity).max(1);
        self.pages.set(pages);
        let page = self.page.get().min(pages - 1);
        self.page.set(page);
        let visible = items
            .iter()
            .enumerate()
            .skip(page * capacity)
            .take(capacity);
        // Keep rows aligned between pages. Center a single short page as a unit.
        let used = if pages == 1 && folder.is_none() {
            items.len().div_ceil(cols as usize) as i32
        } else {
            rows
        };
        // Start decoding the visible page's icons while building its buttons.
        // Keep the paintables on the images so the first frame can reuse them.
        let theme = gtk::IconTheme::for_display(&self.root.display());
        let scale = self.window.scale_factor();
        let direction = self.window.direction();
        let tile_icon = |name: &str, pixels: i32| {
            let Ok(source) = gio::Icon::for_string(name) else {
                return icon(name, pixels);
            };
            let paint = theme.lookup_by_gicon(
                &source,
                pixels,
                scale,
                direction,
                gtk::IconLookupFlags::PRELOAD,
            );
            let image = gtk::Image::from_paintable(Some(&paint));
            image.set_pixel_size(pixels);
            image
        };
        let first_y = top + (body - rh * used) / 2;
        for (i, item) in visible {
            let col = (i % capacity) as i32 % cols;
            let row = (i % capacity) as i32 / cols;
            let x = (w - cell * cols) / 2 + col * cell;
            let y = first_y + rh * row;
            let button = gtk::Button::new();
            button.add_css_class("app-tile");
            let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
            content.set_valign(gtk::Align::Center);
            let (title, id) = match item {
                Slot::App(id) => {
                    let Some(a) = by_id.get(id.as_str()) else {
                        continue;
                    };
                    content.append(&tile_icon(&a.icon, size));
                    (a.name.clone(), Some(id.clone()))
                }
                Slot::Folder { name, apps } => {
                    let box_ = gtk::Grid::builder()
                        .column_spacing(4)
                        .row_spacing(4)
                        .halign(gtk::Align::Center)
                        .width_request(size)
                        .height_request(size)
                        .build();
                    box_.add_css_class("folder-icon");
                    for (n, item) in apps.iter().take(4).enumerate() {
                        if let Some(a) = by_id.get(item.as_str()) {
                            box_.attach(
                                &tile_icon(&a.icon, (size - 16) / 2),
                                n as i32 % 2,
                                n as i32 / 2,
                                1,
                                1,
                            );
                        }
                    }
                    content.append(&box_);
                    (name.clone(), None)
                }
            };
            content.append(&caption(&title, cell - 18));
            button.set_child(Some(&content));
            button.set_tooltip_text(Some(&title));
            let weak = Rc::downgrade(self);
            let launch = id.clone();
            button.connect_clicked(move |_| {
                if let Some(v) = weak.upgrade() {
                    if let Some(id) = &launch {
                        v.dismiss();
                        v.launch(id, false)
                    } else {
                        v.enter(View::Folder(i))
                    }
                }
            });
            self.context(&button, id.clone(), Some(i));
            self.source(
                &button,
                Drag {
                    slot: Some(i),
                    app: id,
                },
            );
            self.drop_at(&button, i, false);
            self.put(&button, x, y, cell, rh);
            self.target(&button);
        }
        if pages > 1 {
            for (next, symbol) in [(false, "go-previous-symbolic"), (true, "go-next-symbolic")] {
                if (next && page + 1 == pages) || (!next && page == 0) {
                    continue;
                }
                let arrow = gtk::Button::new();
                arrow.set_child(Some(&gtk::Image::from_icon_name(symbol)));
                arrow.add_css_class("page-arrow");
                let weak = Rc::downgrade(self);
                arrow.connect_clicked(move |_| {
                    if let Some(v) = weak.upgrade() {
                        v.step(if next { 1 } else { -1 });
                    }
                });
                let index = if next {
                    ((page + 1) * capacity).min(items.len() - 1)
                } else {
                    (page - 1) * capacity
                };
                self.drop_at(&arrow, index, true);
                self.put(
                    &arrow,
                    if next { w - 40 } else { 0 },
                    top + body / 2 - 20,
                    40,
                    40,
                );
            }
            let step = (w / (pages as i32 + 1)).min(28);
            for i in 0..pages {
                let b = gtk::Button::new();
                b.add_css_class("page-dot");
                b.set_child(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
                if i == page {
                    b.add_css_class("current");
                }
                b.set_tooltip_text(Some(&(i + 1).to_string()));
                let weak = Rc::downgrade(self);
                b.connect_clicked(move |_| {
                    if let Some(v) = weak.upgrade() {
                        v.open_page(i)
                    }
                });
                self.drop_at(&b, i * capacity, true);
                self.put(
                    &b,
                    (w - step * pages as i32) / 2 + step * i as i32,
                    bottom - 34,
                    step,
                    26,
                );
            }
        }
    }

    pub(super) fn open_page(self: &Rc<Self>, index: usize) {
        if index >= self.pages.get() || index == self.page.get() {
            return;
        }
        let old = self.page.replace(index);
        self.paint(
            if old < index {
                Transition::SlideLeft
            } else {
                Transition::SlideRight
            },
            200,
        );
    }

    fn source(self: &Rc<Self>, button: &gtk::Button, item: Drag) {
        let source = gtk::DragSource::new();
        source.set_actions(gdk::DragAction::MOVE);
        let weak = Rc::downgrade(self);
        source.connect_prepare(move |src, _, _| {
            let v = weak.upgrade()?;
            if let Some(id) = &item.app
                && let Some(app) = v.app.upgrade()
                && let Some(catalog) = app.catalog.borrow().as_ref()
                && let Some(entry) = catalog.entries.iter().find(|e| e.id == *id)
            {
                crate::app_drag::icon(src, &src.widget()?, &entry.icon);
            }
            v.drag.replace(Some(item.clone()));
            let internal = gdk::ContentProvider::for_value(&"uflinux-launcher".to_value());
            Some(
                if let Some(app) = item.app.as_deref().and_then(crate::app_drag::content) {
                    gdk::ContentProvider::new_union(&[internal, app])
                } else {
                    internal
                },
            )
        });
        let weak = Rc::downgrade(self);
        source.connect_drag_end(move |_, _, _| {
            if let Some(v) = weak.upgrade() {
                v.drag.take();
            }
        });
        button.add_controller(source);
    }

    fn drop_at(self: &Rc<Self>, button: &gtk::Button, index: usize, page: bool) {
        let target = gtk::DropTarget::new(String::static_type(), gdk::DragAction::MOVE);
        let weak = Rc::downgrade(self);
        target.connect_drop(move |target, _, x, _| {
            let Some(v) = weak.upgrade() else {
                return false;
            };
            let Some(Drag {
                slot: Some(from), ..
            }) = v.drag.take()
            else {
                return false;
            };
            let ratio = x / target.widget().map_or(1, |b| b.width().max(1)) as f64;
            let folder = v.folder();
            let merge = !page && folder.is_none() && (0.26..0.74).contains(&ratio);
            let after = if page { index > from } else { ratio >= 0.5 };
            v.change(|lib| lib.move_item(folder, from, index, merge, after));
            true
        });
        button.add_controller(target);
    }

    fn pin_drop(self: &Rc<Self>, button: &gtk::Button, index: usize) {
        let target = gtk::DropTarget::new(String::static_type(), gdk::DragAction::MOVE);
        let weak = Rc::downgrade(self);
        target.connect_drop(move |target, _, x, _| {
            let Some(v) = weak.upgrade() else {
                return false;
            };
            let Some(Drag { app: Some(id), .. }) = v.drag.take() else {
                return false;
            };
            let Some(app) = v.app.upgrade() else {
                return false;
            };
            let after = x > target.widget().map_or(0, |b| b.width()) as f64 / 2.;
            if let Some(panel) = app.panel.borrow().as_ref()
                && panel.insert_pin(&id, index + after as usize)
            {
                let weak = Rc::downgrade(&v);
                glib::idle_add_local_once(move || {
                    if let Some(v) = weak.upgrade() {
                        v.update_dash()
                    }
                });
                return true;
            }
            false
        });
        button.add_controller(target);
    }

    pub(super) fn update_dash(self: &Rc<Self>) {
        let Some(dash) = &self.dash else { return };
        let groups = self.groups();
        let key = groups
            .iter()
            .map(|g| (g.id.clone(), g.pinned, !g.windows.is_empty()))
            .collect::<Vec<_>>();
        if dash.first_child().is_some() && self.last_groups.borrow().as_slice() == key.as_slice() {
            return;
        }
        self.last_groups.replace(key);
        while let Some(c) = dash.first_child() {
            dash.remove(&c);
        }
        let mut pins = 0usize;
        for group in groups {
            if group.pinned {
                pins += 1;
            }
            let b = gtk::Button::new();
            b.set_child(Some(&icon(
                &group.icon,
                if self.size.1 < 660 { 32 } else { 46 },
            )));
            b.set_tooltip_text(Some(&group.name));
            if !group.windows.is_empty() {
                b.add_css_class("running");
            }
            let weak = Rc::downgrade(self);
            let id = group.id.clone();
            b.connect_clicked(move |_| {
                if let Some(v) = weak.upgrade() {
                    let found = v.groups().into_iter().find(|g| g.id == id);
                    if let Some(win) = found.as_ref().and_then(|g| g.windows.first()) {
                        v.focus_window(win.id)
                    } else {
                        v.dismiss();
                        v.launch(&id, false)
                    }
                }
            });
            self.context(&b, Some(group.id.clone()), None);
            self.source(
                &b,
                Drag {
                    slot: None,
                    app: Some(group.id),
                },
            );
            self.pin_drop(&b, pins.saturating_sub(1));
            dash.append(&b);
        }
        let grid = gtk::Button::new();
        grid.set_child(Some(&gtk::Image::from_icon_name("view-app-grid-symbolic")));
        grid.add_css_class("show-apps");
        grid.set_tooltip_text(Some(&crate::tr("Show applications")));
        let weak = Rc::downgrade(self);
        grid.connect_clicked(move |_| {
            if let Some(v) = weak.upgrade() {
                v.toggle_grid();
            }
        });
        self.pin_drop(&grid, pins);
        dash.append(&grid);
    }
    pub(super) fn close_menu(&self) {
        if let Some(p) = self.menu.take() {
            p.popdown();
            if p.parent().is_some() {
                p.unparent();
            }
        }
    }
    fn context(self: &Rc<Self>, button: &gtk::Button, id: Option<String>, slot: Option<usize>) {
        let click = gtk::GestureClick::new();
        click.set_button(3);
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |gesture, _, _, _| {
            let Some(v) = weak.upgrade() else { return };
            let Some(anchor) = gesture.widget() else {
                return;
            };
            v.close_menu();
            let pop = gtk::Popover::new();
            pop.set_parent(&anchor);
            let menu = gtk::Box::new(gtk::Orientation::Vertical, 3);
            let add = |name: String, action: Box<dyn Fn(&Rc<Overview>)>| {
                let b = gtk::Button::with_label(&name);
                b.add_css_class("flat");
                let weak = Rc::downgrade(&v);
                b.connect_clicked(move |_| {
                    if let Some(v) = weak.upgrade() {
                        v.close_menu();
                        action(&v);
                    }
                });
                menu.append(&b);
            };
            if let Some(id) = id.clone() {
                let pinned = v.groups().iter().any(|g| g.id == id && g.pinned);
                let can_create = v.app.upgrade().is_some_and(|app| {
                    app.catalog.borrow().as_ref().is_some_and(|catalog| {
                        catalog.entries.iter().any(|a| a.id == id && a.new_window)
                    })
                });
                for (title, new) in [(crate::tr("Open"), false), (crate::tr("New window"), true)] {
                    if new && !can_create {
                        continue;
                    }
                    let id = id.clone();
                    add(
                        title,
                        Box::new(move |v| {
                            v.dismiss();
                            v.launch(&id, new);
                        }),
                    );
                }
                add(
                    if pinned {
                        crate::tr("Unpin from taskbar")
                    } else {
                        crate::tr("Pin to taskbar")
                    },
                    Box::new(move |v| {
                        if let Some(app) = v.app.upgrade()
                            && let Some(p) = app.panel.borrow().as_ref()
                        {
                            p.toggle_pin(&id);
                        }
                        v.update_dash();
                    }),
                );
                if let (Some(i), Some(j)) = (v.folder(), slot) {
                    add(
                        crate::tr("Remove from folder"),
                        Box::new(move |v| {
                            v.view.set(View::Apps);
                            v.change(|l| l.extract(i, Some(j)))
                        }),
                    );
                }
            } else if let Some(i) = slot {
                add(
                    crate::tr("Rename folder"),
                    Box::new(move |v| {
                        v.enter(View::Folder(i));
                        if let Some(e) = v.focus_name.upgrade() {
                            e.grab_focus();
                            e.select_region(0, -1);
                        }
                    }),
                );
                add(
                    crate::tr("Remove folder"),
                    Box::new(move |v| v.change(|l| l.extract(i, None))),
                );
            }
            pop.set_child(Some(&menu));
            v.menu.replace(Some(pop.clone()));
            pop.popup();
        });
        button.add_controller(click);
    }
}
