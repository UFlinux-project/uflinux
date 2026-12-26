use super::*;
use std::collections::HashSet;

// These keys outlive a repaint, never the current query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Key {
    App(String),
    Window(u64),
    Setting(search_index::Destination),
    File(String),
}

pub(crate) struct Terms {
    name: String,
    id: String,
    description: String,
}

impl Terms {
    fn new(a: &crate::catalog::Entry) -> Self {
        Self {
            name: search_index::normalize(&a.name),
            id: search_index::normalize(&a.id),
            description: search_index::normalize(&a.description),
        }
    }

    fn rank(&self, q: &str) -> Option<u8> {
        score(&self.name, q)
            .or_else(|| score(&self.id, q).map(|_| 4))
            .or_else(|| score(&self.description, q).map(|_| 5))
    }
}

fn score(s: &str, query: &str) -> Option<u8> {
    if query.is_empty() {
        return None;
    }
    if s == query {
        Some(0)
    } else if s.starts_with(query) {
        Some(1)
    } else if query
        .split_whitespace()
        .all(|word| s.split_whitespace().any(|w| w.starts_with(word)))
    {
        Some(2)
    } else if s.contains(query) {
        Some(3)
    } else {
        None
    }
}

fn window_rank(title: &str, app_id: &str, q: &str) -> Option<u8> {
    score(&search_index::normalize(title), q).or_else(|| score(&search_index::normalize(app_id), q))
}

// Keep only the visible rows. Reordering an existing button preserves its
// accessible object, keyboard focus and icon even when providers finish late.
#[derive(PartialEq)]
struct Item {
    key: Key,
    title: String,
    detail: String,
    image: String,
}

struct Section {
    title: gtk::Label,
    list: gtk::Box,
    rows: Vec<(Item, gtk::Button)>,
}

pub(super) struct Page {
    pub(super) bounds: (i32, i32),
    sections: [Section; 4],
    status: gtk::Label,
    scroll: gtk::ScrolledWindow,
}

impl Page {
    fn new(v: &Overview, width: i32, top: i32, bottom: i32) -> Self {
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        list.add_css_class("result-list");
        list.set_margin_start(10);
        list.set_margin_end(10);
        let section = |name: String, orientation| {
            let title = gtk::Label::new(Some(&name));
            title.set_xalign(0.);
            title.add_css_class("heading");
            title.set_margin_top(14);
            title.set_margin_bottom(4);
            title.set_margin_start(10);
            list.append(&title);
            let rows = gtk::Box::new(orientation, 0);
            list.append(&rows);
            Section {
                title,
                list: rows,
                rows: Vec::new(),
            }
        };
        let sections = [
            section(crate::tr("Applications"), gtk::Orientation::Horizontal),
            section(crate::tr("Open windows"), gtk::Orientation::Vertical),
            section(crate::tr("Settings"), gtk::Orientation::Vertical),
            section(crate::tr("Files and folders"), gtk::Orientation::Vertical),
        ];
        let status = gtk::Label::new(None);
        status.add_css_class("title-2");
        status.set_margin_top(64);
        list.append(&status);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&list)
            .build();
        v.put(&scroll, (v.size.0 - width) / 2, top, width, bottom - top);
        Self {
            bounds: (top, bottom),
            sections,
            status,
            scroll,
        }
    }
}

impl Section {
    fn update(&mut self, v: &Rc<Overview>, rows: Vec<Item>, width: i32) {
        self.title.set_visible(!rows.is_empty());
        self.list.set_visible(!rows.is_empty());
        let mut old = std::mem::take(&mut self.rows);
        for item in rows {
            let previous = self.rows.last().map(|(_, b)| b);
            let button = if let Some(i) = old.iter().position(|(existing, _)| existing == &item) {
                let (_, button) = old.swap_remove(i);
                if button.prev_sibling().as_ref() != previous.map(|b| b.upcast_ref()) {
                    self.list.reorder_child_after(&button, previous);
                }
                button
            } else {
                let button = v.result_button(&item, width);
                self.list.insert_child_after(&button, previous);
                button
            };
            v.result_keys.borrow_mut().push(item.key.clone());
            v.targets.borrow_mut().push(button.clone());
            self.rows.push((item, button));
        }
        for (_, button) in old {
            self.list.remove(&button);
        }
    }
}

impl Overview {
    // An unrelated title change cannot affect the displayed search results.
    pub(super) fn search_unchanged(&self, before: &(u32, Spaces), query: &str) -> bool {
        let after = self.state.borrow();
        if before.0 != after.0 || !model::same_layout(&before.1, &after.1) {
            return false;
        }
        let q = search_index::normalize(query);
        before
            .1
            .iter()
            .flatten()
            .zip(after.1.iter().flatten())
            .all(|(old, new)| {
                old.1 == new.1
                    || (window_rank(&old.1, &old.2, &q).is_none()
                        && window_rank(&new.1, &new.2, &q).is_none())
            })
    }

    pub(super) fn queue_results(self: &Rc<Self>) {
        if self.results_queued.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        self.root.add_tick_callback(move |_, _| {
            if let Some(v) = weak.upgrade() {
                v.flush_results();
            }
            glib::ControlFlow::Break
        });
    }

    pub(super) fn flush_results(self: &Rc<Self>) {
        if self.results_queued.replace(false) {
            self.paint(Transition::None, 0);
        }
    }

    pub(super) fn restore_selection(&self) {
        if self.results_page.borrow().is_none() {
            return;
        }
        let chosen = self.chosen.borrow();
        let selected = chosen.as_ref().map_or(Some(0), |key| {
            self.result_keys.borrow().iter().position(|k| k == key)
        });
        // Once the selected result disappears, a fresh navigation key or
        // edited query is needed, even if a later reply repopulates the list.
        if selected.is_none() {
            self.selection_lost.set(true);
        }
        let selected = selected.filter(|_| !self.selection_lost.get());
        self.selected.set(selected.unwrap_or(0));
        for (i, b) in self.targets.borrow().iter().enumerate() {
            if Some(i) == selected {
                b.add_css_class("selected");
                if chosen.is_some() && !b.has_focus() {
                    b.grab_focus();
                }
            } else {
                b.remove_css_class("selected");
            }
        }
        if selected.is_none() {
            self.focus_input();
        }
    }

    fn result_button(self: &Rc<Self>, item: &Item, width: i32) -> gtk::Button {
        let b = gtk::Button::new();
        if matches!(item.key, Key::App(_)) {
            let col = gtk::Box::new(gtk::Orientation::Vertical, 6);
            col.append(&icon(&item.image, 50));
            col.append(&caption(&item.title, 100));
            b.set_width_request(110);
            b.add_css_class("app-tile");
            b.set_tooltip_text(Some(&item.title));
            b.set_child(Some(&col));
        } else {
            b.add_css_class("result-row");
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            line.append(&icon(&item.image, 30));
            let labels = gtk::Box::new(gtk::Orientation::Vertical, 2);
            let name = caption(&item.title, width - 110);
            name.set_xalign(0.);
            labels.append(&name);
            if !item.detail.is_empty() {
                let sub = caption(&item.detail, width - 110);
                sub.set_xalign(0.);
                sub.add_css_class("dim-label");
                sub.add_css_class("caption");
                labels.append(&sub);
            }
            line.append(&labels);
            b.set_child(Some(&line));
        }
        let weak = Rc::downgrade(self);
        let key = item.key.clone();
        b.connect_clicked(move |_| {
            let Some(v) = weak.upgrade() else { return };
            match &key {
                Key::App(id) => {
                    v.dismiss();
                    v.launch(id, false);
                }
                Key::Window(id) => v.focus_window(*id),
                Key::Setting(d) => {
                    if let Some(app) = v.app.upgrade() {
                        app.open_setting(d.page, d.target);
                    }
                }
                Key::File(path) => {
                    v.dismiss();
                    let uri = gio::File::for_path(path).uri();
                    let Some(app) = v.app.upgrade() else { return };
                    let context = crate::graphics::launch_context(&v.root.display());
                    glib::spawn_future_local(async move {
                        if let Err(e) = crate::graphics::open_uri(&uri, &context).await {
                            app.notifications
                                .report(&crate::tr("Could not open file"), &e.to_string());
                        }
                    });
                }
            }
        });
        b
    }

    pub(super) fn results(self: &Rc<Self>, app: &App, query: &str, top: i32, bottom: i32) {
        let width = (self.size.0 - 48).min(790);
        let mut rows: [Vec<Item>; 4] = Default::default();
        let q = search_index::normalize(query);
        if let Some(catalog) = app.catalog.borrow().as_ref() {
            let mut found = Vec::new();
            let mut ids = HashSet::new();
            let mut terms = app.search_terms.borrow_mut();
            let index = terms
                .get_or_insert_with(|| catalog.entries.iter().map(|a| Terms::new(a)).collect());
            for (a, term) in catalog.entries.iter().zip(index) {
                let rank = term.rank(&q);
                if let Some(rank) = rank {
                    found.push((rank, a));
                    ids.insert(a.id.clone());
                }
            }
            self.search.results(|apps, _| {
                for hit in &apps.hits {
                    if let Some(a) = catalog.find_path(std::path::Path::new(&hit.path))
                        && ids.insert(a.id.clone())
                    {
                        found.push((6, a));
                    }
                }
            });
            found.sort_by_key(|(rank, _)| *rank);
            let limit = ((width - 24) / 112).clamp(1, 6) as usize;
            rows[0].extend(found.into_iter().take(limit).map(|(_, a)| Item {
                key: Key::App(a.id.clone()),
                title: a.name.clone(),
                detail: String::new(),
                image: a.icon.clone(),
            }));
        }
        let state = self.state.borrow();
        let mut wins = state
            .1
            .iter()
            .flatten()
            .filter_map(|(id, title, app_id, ..)| {
                window_rank(title, app_id, &q).map(|rank| (rank, *id, title, app_id))
            })
            .collect::<Vec<_>>();
        wins.sort_by_key(|(rank, ..)| *rank);
        let groups = self.groups();
        for (_, id, title, app_id) in wins.into_iter().take(5) {
            let group = groups.iter().find(|g| g.windows.iter().any(|w| w.id == id));
            rows[1].push(Item {
                key: Key::Window(id),
                title: title.clone(),
                detail: group.map_or(app_id, |g| &g.name).clone(),
                image: group.map_or(app_id, |g| &g.icon).clone(),
            });
        }
        drop(state);
        let index = self.settings.get_or_init(search_index::index);
        let snapshot = app.quick.state.borrow();
        let monitors = search_index::DisplayTargets::new(&snapshot.displays);
        for i in search_index::rank(index, query)
            .into_iter()
            .filter(|&i| {
                let d = index[i].destination;
                (snapshot.haptics.visible() || d.page != "haptics")
                    && (snapshot.bluetooth.available || d.page != "bluetooth")
                    && monitors.includes(d)
            })
            .take(5)
        {
            let e = &index[i];
            rows[2].push(Item {
                key: Key::Setting(e.destination),
                title: e.name.clone(),
                detail: if e.destination.target.is_empty() {
                    String::new()
                } else {
                    e.parent.clone()
                },
                image: "preferences-system-symbolic".into(),
            });
        }
        drop(snapshot);
        let mut pending = false;
        self.search.results(|apps, files| {
            pending = apps.pending || files.pending;
            for hit in &files.hits {
                rows[3].push(Item {
                    key: Key::File(hit.path.clone()),
                    title: hit.name.clone(),
                    detail: hit.path.clone(),
                    image: if hit.kind == "folder" || hit.kind == "directory" {
                        "folder"
                    } else {
                        "text-x-generic"
                    }
                    .into(),
                });
            }
        });
        let mut current = self.results_page.borrow_mut();
        let page = current.get_or_insert_with(|| Page::new(self, width, top, bottom));
        for (section, entries) in page.sections.iter_mut().zip(rows) {
            section.update(self, entries, width);
        }
        if self.chosen.borrow().is_none() {
            page.scroll.vadjustment().set_value(0.);
        }
        let empty = self.targets.borrow().is_empty();
        page.status.set_visible(empty);
        if empty {
            page.status.set_label(&if pending {
                crate::tr("Searching…")
            } else {
                crate::tr("No results")
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalized_terms_preserve_ranking_without_matching_empty_queries() {
        let term = Terms::new(&crate::catalog::Entry {
            name: "Text Editor".into(),
            id: "org.example.Write.desktop".into(),
            description: "Edit documents".into(),
            ..Default::default()
        });
        for (text, rank) in [
            ("text editor", Some(0)),
            ("TEXT", Some(1)),
            ("ed tex", Some(2)),
            ("write", Some(4)),
            ("documents", Some(5)),
            ("--?!", None),
        ] {
            assert_eq!(term.rank(&search_index::normalize(text)), rank);
        }
        assert_eq!(score("", ""), None);
    }
}
