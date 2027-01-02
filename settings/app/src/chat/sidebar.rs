use super::*;
// xgettext cannot see literals inside glib::clone! callbacks.
const CHAT_OPTIONS: &str = mark("Chat options");

// Group headings are non-selectable list items and keep the first matching
// summary for Enter in the search field.
type Item = (Summary, Option<String>);
pub(super) struct Sidebar {
    pub view: adw::ToolbarView,
    pub search: gtk::SearchEntry,
    resume: gtk::Button,
    store: gio::ListStore,
    selection: gtk::SingleSelection,
    list: gtk::ListView,
    more: gtk::Button,
    pub(super) enable: gtk::Button,
    status: gtk::Label,
}
fn group(t: i64) -> String {
    let midnight = |d: &glib::DateTime| {
        glib::DateTime::from_utc(d.year(), d.month(), d.day_of_month(), 0, 0, 0.)
    };
    let days = glib::DateTime::now_local()
        .and_then(|now| {
            glib::DateTime::from_unix_local(t)
                .and_then(|d| Ok(midnight(&now)?.difference(&midnight(&d)?).as_days()))
        })
        .unwrap_or(31);
    tr(match days {
        ..=0 => "Today",
        1 => "Yesterday",
        2..=7 => "Previous 7 days",
        8..=30 => "Previous 30 days",
        _ => "Older",
    })
    .to_string()
}
fn line(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .single_line_mode(true)
        .build()
}
impl Sidebar {
    pub fn new(p: &Profile) -> Self {
        let view = adw::ToolbarView::new();
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&adw::WindowTitle::new(&tr("Chats"), "")));
        let resume = icon("go-next-symbolic", "Back to chat");
        header.pack_end(&resume);
        view.add_top_bar(&header);
        let search = gtk::SearchEntry::builder()
            .placeholder_text(tr("Search chats"))
            .search_delay(150)
            .margin_start(12)
            .margin_end(12)
            .margin_top(6)
            .margin_bottom(8)
            .visible(p.history)
            .build();
        view.add_top_bar(&search);
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::SingleSelection::new(Some(store.clone()));
        selection.set_autoselect(false);
        selection.set_can_unselect(true);
        let list = gtk::ListView::builder()
            .model(&selection)
            .single_click_activate(true)
            .css_classes(["navigation-sidebar"])
            .build();
        let more = gtk::Button::builder()
            .label(tr("More chats"))
            .css_classes(["flat"])
            .visible(false)
            .build();
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .build();
        let status = gtk::Label::builder()
            .wrap(true)
            .justify(gtk::Justification::Center)
            .css_classes(["dim-label"])
            .margin_start(14)
            .margin_end(14)
            .margin_top(22)
            .label(tr("Chat history is off"))
            .visible(!p.history)
            .build();
        let enable = gtk::Button::builder()
            .label(tr("Enable history"))
            .halign(gtk::Align::Center)
            .visible(!p.history)
            .build();
        content.append(&status);
        content.append(&enable);
        let scroller = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&list)
            .build();
        content.append(&scroller);
        content.append(&more);
        view.set_content(Some(&content));
        let settings = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("emblem-system-symbolic")
                    .label(tr("AI Settings"))
                    .build(),
            )
            .css_classes(["flat"])
            .margin_start(8)
            .margin_end(8)
            .margin_bottom(8)
            .build();
        settings.connect_clicked(|_| assistant::open(false));
        view.add_bottom_bar(&settings);
        Self {
            view,
            search,
            resume,
            store,
            selection,
            list,
            more,
            enable,
            status,
        }
    }
    pub fn unselect(&self) {
        self.selection.set_selected(gtk::INVALID_LIST_POSITION)
    }
    fn item(&self, i: u32) -> Option<Summary> {
        Some(
            self.store
                .item(i)?
                .downcast::<glib::BoxedAnyObject>()
                .ok()?
                .borrow::<Item>()
                .0
                .clone(),
        )
    }
}
impl Chat {
    fn current(&self) -> Summary {
        Summary {
            id: self.id.borrow().clone(),
            title: self.title.title().to_string(),
            updated: 0,
            last: 0,
            matched: None,
            excerpt: String::new(),
        }
    }
    pub(super) fn latest(self: &Rc<Self>) {
        self.open(self.current(), Some(vec![]))
    }
    pub(super) fn connect_sidebar(self: &Rc<Self>) {
        self.earlier.connect_clicked(glib::clone!(
            #[weak(rename_to=c)]
            self,
            move |_| {
                let mut pages = c.pages.borrow().clone();
                let before = c
                    .visible_turns
                    .borrow()
                    .iter()
                    .map(|(_, i)| *i)
                    .find(|id| *id > 0);
                if let Some(id) = before {
                    pages.push(id);
                    c.open(c.current(), Some(pages))
                } else {
                    c.latest()
                }
            }
        ));
        let s = &self.sidebar;
        self.split
            .bind_property("collapsed", &s.resume, "visible")
            .sync_create()
            .build();
        s.resume.connect_clicked(glib::clone!(
            #[weak(rename_to=c)]
            self,
            move |_| c.split.set_show_content(true)
        ));
        s.search.connect_activate(glib::clone!(
            #[weak(rename_to=c)]
            self,
            move |_| {
                if let Some(item) = c.sidebar.item(0) {
                    c.open(item, None)
                }
            }
        ));
        s.enable.connect_clicked(glib::clone!(
            #[weak(rename_to=c)]
            self,
            move |_| {
                let mut cfg = Config::load();
                if cfg.active() != Some(&c.profile) {
                    return;
                }
                cfg.profile.as_mut().unwrap().history = true;
                if let Err(e) = cfg.save() {
                    c.toast(&e.to_string());
                    return;
                }
                if let Some(win) = c.window.upgrade() {
                    let app = c.application.clone();
                    glib::spawn_future_local(async move {
                        let _hold = app.hold();
                        assistant::notify().await;
                        if win.is_visible() {
                            win.close()
                        }
                        app.activate();
                    });
                }
            }
        ));
        s.search.connect_search_changed(glib::clone!(
            #[weak(rename_to=c)]
            self,
            move |_| c.refresh(false)
        ));
        s.more.connect_clicked(glib::clone!(
            #[weak(rename_to=c)]
            self,
            move |_| c.refresh(true)
        ));
        s.list.connect_activate(glib::clone!(
            #[weak(rename_to=c)]
            self,
            move |_, i| {
                if let Some(item) = c.sidebar.item(i) {
                    c.open(item, None)
                }
            }
        ));
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_bind(glib::clone!(
            #[weak(rename_to=c)]
            self,
            move |_, item| {
                let item = item.downcast_ref::<gtk::ListItem>().unwrap();
                let obj = item.item().and_downcast::<glib::BoxedAnyObject>().unwrap();
                let (summary, date) = &*obj.borrow::<Item>();
                item.set_selectable(date.is_none());
                item.set_activatable(date.is_none());
                item.set_focusable(date.is_none());
                if let Some(date) = date {
                    let l = line(date);
                    l.add_css_class("caption-heading");
                    l.add_css_class("dim-label");
                    l.set_margin_top(6);
                    item.set_child(Some(&l));
                    return;
                }
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                let labels = gtk::Box::new(gtk::Orientation::Vertical, 1);
                labels.set_valign(gtk::Align::Center);
                labels.append(&line(&summary.title));
                if !summary.excerpt.is_empty() {
                    let clean = summary
                        .excerpt
                        .replace(['*', '`'], "")
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    let l = line(&clean);
                    l.add_css_class("caption");
                    l.add_css_class("dim-label");
                    labels.append(&l);
                }
                row.append(&labels);
                let menu = gtk::MenuButton::builder()
                    .icon_name("view-more-symbolic")
                    .tooltip_text(tr(CHAT_OPTIONS))
                    .css_classes(["flat", "circular"])
                    .build();
                let actions = gtk::Box::new(gtk::Orientation::Vertical, 2);
                let pop = gtk::Popover::builder().child(&actions).build();
                for delete in [false, true] {
                    let button = gtk::Button::with_label(&tr(if delete {
                        "Delete chat"
                    } else {
                        "Rename chat"
                    }));
                    button.add_css_class("flat");
                    if delete {
                        button.add_css_class("error");
                    }
                    let summary = summary.clone();
                    button.connect_clicked(glib::clone!(
                        #[weak]
                        c,
                        #[weak]
                        pop,
                        move |_| {
                            pop.popdown();
                            c.edit(summary.clone(), delete)
                        }
                    ));
                    actions.append(&button);
                }
                menu.set_popover(Some(&pop));
                row.append(&menu);
                item.set_child(Some(&row));
            }
        ));
        s.list.set_factory(Some(&factory));
    }
    fn edit(self: &Rc<Self>, item: Summary, delete: bool) {
        let Some(win) = self.window.upgrade() else {
            return;
        };
        let dialog = adw::AlertDialog::builder()
            .heading(tr(if delete {
                "Delete this chat?"
            } else {
                "Rename chat"
            }))
            .body_use_markup(false)
            .build();
        let name = gtk::Entry::builder()
            .text(&item.title)
            .max_length(96)
            .activates_default(true)
            .build();
        if delete {
            dialog.set_body(&item.title)
        } else {
            dialog.set_extra_child(Some(&name))
        }
        dialog.add_response("cancel", &tr("Cancel"));
        dialog.add_response("ok", &tr(if delete { "Delete" } else { "Save" }));
        dialog.set_response_appearance(
            "ok",
            if delete {
                adw::ResponseAppearance::Destructive
            } else {
                adw::ResponseAppearance::Suggested
            },
        );
        dialog.set_default_response(Some(if delete { "cancel" } else { "ok" }));
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to=c)]
            self,
            async move {
                if dialog.choose_future(Some(&win)).await != "ok" {
                    return;
                }
                let title = name.text().trim().to_owned();
                let method = if delete { "delete-chat" } else { "rename-chat" };
                if let Err(e) =
                    assistant::call(json!({"method":method,"conversation":item.id,"title":title}))
                        .await
                {
                    c.toast(&e);
                    return;
                }
                if delete {
                    c.drafts.borrow_mut().remove(&item.id);
                } else if *c.id.borrow() == item.id {
                    c.title.set_title(&title)
                }
                c.refresh(false);
            }
        ));
    }
    pub(super) fn refresh(self: &Rc<Self>, more: bool) {
        if !self.profile.history {
            return;
        }
        let s = &self.sidebar;
        let seq = self.seq.get().wrapping_add(1);
        self.seq.set(seq);
        let prev = if more {
            s.item(s.store.n_items().saturating_sub(1))
        } else {
            None
        };
        let req = json!({"method":"list-chats","before":prev.as_ref().map(|x|x.last),"query":s.search.text().as_str()});
        s.more.set_sensitive(false);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let res = assistant::call(req)
                .await
                .and_then(|r| serde_json::from_str::<Vec<Summary>>(&r).map_err(|e| e.to_string()));
            let Some(c) = weak.upgrade() else { return };
            if c.seq.get() != seq {
                return;
            }
            let s = &c.sidebar;
            s.more.set_sensitive(true);
            let items = match res {
                Ok(v) => v,
                Err(e) => {
                    c.toast(&e);
                    return;
                }
            };
            s.more.set_visible(items.len() == chats::CHATS);
            let mut date = prev.map(|p| group(p.updated)).unwrap_or_default();
            let mut selected = None;
            let start = if more { s.store.n_items() } else { 0 };
            let mut batch = Vec::new();
            for item in items {
                let next = group(item.updated);
                let heading = (date != next).then(|| next.clone());
                date = next;
                if heading.is_some() {
                    batch.push(glib::BoxedAnyObject::new((item.clone(), heading)));
                }
                if item.id == *c.id.borrow() {
                    selected = Some(start + batch.len() as u32)
                }
                batch.push(glib::BoxedAnyObject::new((item, None::<String>)));
            }
            s.store.splice(start, s.store.n_items() - start, &batch);
            if let Some(i) = selected {
                s.selection.set_selected(i)
            }
            s.status.set_label(&tr(if s.search.text().is_empty() {
                "No saved chats yet"
            } else {
                "No matching chats"
            }));
            s.status.set_visible(s.store.n_items() == 0);
        });
    }
    fn open(self: &Rc<Self>, item: Summary, pages: Option<Vec<i64>>) {
        if self.busy() {
            return;
        }
        let switching = pages.is_none() && *self.id.borrow() != item.id;
        let old = self.draft();
        let mut draft = if switching {
            self.drafts
                .borrow_mut()
                .remove(&item.id)
                .unwrap_or_default()
        } else {
            Draft {
                text: old.text.clone(),
                files: old.files,
                ..Default::default()
            }
        };
        if let Some(pages) = pages {
            draft.pages = pages
        } else if let Some(id) = item.matched
            && id < item.last
        {
            draft.pages = vec![id + 1];
            draft.offset = None
        }
        let before = draft.pages.last().copied();
        self.lock(true);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = assistant::call(
                json!({"method":"get-chat","conversation":item.id,"before":before}),
            )
            .await
            .and_then(|s| serde_json::from_str::<Vec<Turn>>(&s).map_err(|e| e.to_string()));
            let Some(c) = weak.upgrade() else { return };
            c.lock(false);
            let turns = match result {
                Ok(t) if !t.is_empty() => t,
                Ok(_) => {
                    c.toast(&tr("No earlier messages"));
                    return;
                }
                Err(e) => {
                    c.toast(&e);
                    return;
                }
            };
            if switching {
                if c.empty.is_visible() {
                    c.draft_new.replace(old);
                } else {
                    c.drafts.borrow_mut().insert(c.id.borrow().clone(), old);
                }
            }
            c.reset();
            c.title.set_title(&item.title);
            c.id.replace(item.id.clone());
            c.pages.replace(draft.pages.clone());
            c.earlier.set_visible(turns[0].has_older);
            for t in turns {
                let turn = c.question(&t.question);
                c.remember(&turn, t.id);
                markdown::Reply::new(&turn).render(&t.answer);
                sources::finish(&turn, &t.answer, t.sources);
                if Some(t.id) == item.matched {
                    turn.add_css_class("view");
                }
            }
            if draft.pages.pop().is_some() {
                let newer = gtk::Button::with_label(&tr("Newer messages"));
                newer.set_halign(gtk::Align::Center);
                newer.connect_clicked(glib::clone!(
                    #[weak]
                    c,
                    move |_| c.open(item.clone(), Some(draft.pages.clone()))
                ));
                c.thread.append(&newer);
            }
            c.entry.buffer().set_text(&draft.text);
            c.files.set_active(draft.files);
            c.split.set_show_content(true);
            c.entry.grab_focus();
            if let Some(offset) = draft.offset {
                c.follow.set(false);
                c.scroll.add_tick_callback(glib::clone!(
                    #[weak]
                    c,
                    #[upgrade_or]
                    glib::ControlFlow::Break,
                    move |_, _| {
                        glib::idle_add_local_once(glib::clone!(
                            #[weak]
                            c,
                            move || c.scroll.vadjustment().set_value(offset)
                        ));
                        glib::ControlFlow::Break
                    }
                ));
            }
        });
    }
}

#[cfg(test)]
impl Sidebar {
    pub fn highlight(&self) {
        self.selection.set_selected(1);
    }
    pub fn example(&self) {
        let now = glib::DateTime::now_local().unwrap().to_unix();
        for (i, title) in [
            "Rainfall on the summit trail",
            "Monitor resolutions",
            "Pair headphones",
            "Compare power profiles",
            "Find my hiking notes",
        ]
        .iter()
        .enumerate()
        {
            let heading = match i {
                0 => Some("Today".to_owned()),
                2 => Some("Yesterday".to_owned()),
                _ => None,
            };
            let item = Summary {
                id: i.to_string(),
                title: title.to_string(),
                updated: now,
                last: 0,
                matched: None,
                excerpt: String::new(),
            };
            if heading.is_some() {
                self.store
                    .append(&glib::BoxedAnyObject::new((item.clone(), heading)));
            }
            self.store
                .append(&glib::BoxedAnyObject::new((item, None::<String>)));
        }
    }
}
