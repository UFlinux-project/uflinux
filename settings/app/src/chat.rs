mod activity;
mod catalog;
mod display;
mod markdown;
use crate::widgets::tr;
use adw::prelude::*;
use serde_json::{Value, json};
use settings_core::{ai::*, assistant};
use std::{cell::RefCell, rc::Rc};

// Mark text translated inside glib::clone! callbacks for xgettext.
const fn mark(text: &str) -> &str {
    text
}

pub fn run() {
    // A standalone transient utility only needs GApplication's single-instance
    // activation. Keep window shortcuts local and initialize GTK in the owner.
    glib::set_prgname(Some("org.uflinux.Assistant"));
    glib::set_application_name("UFlinux AI");
    let app = gio::Application::builder()
        .application_id("org.uflinux.Assistant")
        .build();
    let current = glib::WeakRef::<adw::Window>::new();
    app.connect_activate(move |app| {
        if let Some(w) = current.upgrade().filter(|w| w.is_visible()) {
            w.present();
            return;
        }
        let Some(p) = Config::load().active().cloned() else {
            assistant::open(false);
            return;
        };
        if adw::init().is_err() {
            return;
        }
        let chat = window(app, p);
        current.set(chat.window.upgrade().as_ref());
        chat.refresh(false);
    });
    app.run_with_args(&["uflinux-settings"]);
}
mod sidebar;
mod sources;
use chats::{Summary, Turn};
use settings_core::desktop::{COMPACT_WIDTH, SIDEBAR_MAX, SIDEBAR_MIN};
use std::{cell::Cell, collections::HashMap};

#[derive(Default)]
struct Draft {
    text: String,
    offset: Option<f64>,
    files: bool,
    pages: Vec<i64>,
}

struct Chat {
    window: glib::WeakRef<adw::Window>,
    application: gio::Application,
    profile: Profile,
    split: adw::NavigationSplitView,
    title: adw::WindowTitle,
    overlay: adw::ToastOverlay,
    sidebar: sidebar::Sidebar,
    thread: gtk::Box,
    empty: adw::StatusPage,
    scroll: gtk::ScrolledWindow,
    jump: gtk::Button,
    follow: Cell<bool>,
    entry: gtk::TextView,
    files: gtk::ToggleButton,
    send: gtk::Button,
    new: gtk::Button,
    id: RefCell<String>,
    pending: RefCell<String>,
    loading: Cell<bool>,
    drafts: RefCell<HashMap<String, Draft>>,
    pages: RefCell<Vec<i64>>,
    context: RefCell<Vec<(String, String)>>,
    visible_turns: RefCell<std::collections::VecDeque<(gtk::Box, i64)>>,
    earlier: gtk::Button,
    draft_new: RefCell<Draft>,
    seq: Cell<usize>,
}
fn icon(name: &str, label: &str) -> gtk::Button {
    gtk::Button::builder()
        .icon_name(name)
        .tooltip_text(tr(label))
        .css_classes(["flat"])
        .build()
}
fn input(entry: &gtk::TextView) -> String {
    let b = entry.buffer();
    b.text(&b.start_iter(), &b.end_iter(), false).to_string()
}
fn constrain(child: &impl IsA<gtk::Widget>) -> adw::Clamp {
    adw::Clamp::builder()
        .maximum_size(700)
        .tightening_threshold(520)
        .margin_start(20)
        .margin_end(20)
        .child(child)
        .build()
}
fn window(app: &gio::Application, p: Profile) -> Rc<Chat> {
    let win = adw::Window::builder()
        .title(tr("UFlinux AI"))
        .default_width(960)
        .default_height(680)
        .width_request(320)
        .height_request(420)
        .build();
    let view = adw::ToolbarView::new();
    let header = adw::HeaderBar::new();
    let title = adw::WindowTitle::new(
        &tr("New chat"),
        &format!("{} · {}", p.provider, p.chat.trim_end_matches(".gguf")),
    );
    header.set_title_widget(Some(&title));
    let new = icon("document-new-symbolic", "New chat");
    header.pack_end(&new);
    view.add_top_bar(&header);

    let thread = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_top(16)
        .margin_bottom(18)
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&constrain(&thread))
        .build();
    let empty = adw::StatusPage::builder()
        .icon_name("tools-wizard")
        .vexpand(true)
        .title(tr("How can I help?"))
        .description(if p.local() {
            tr("Runs on this computer. You approve each change.")
        } else {
            tr("Chat and approved context go to your provider. You approve each change.")
        })
        .build();
    thread.append(&empty);
    let jump = icon("go-down-symbolic", "Jump to latest");
    jump.remove_css_class("flat");
    jump.add_css_class("circular");
    jump.add_css_class("osd");
    jump.set_halign(gtk::Align::Center);
    jump.set_valign(gtk::Align::End);
    jump.set_margin_bottom(10);
    jump.set_visible(false);
    let overlay = gtk::Overlay::builder().child(&scroll).build();
    overlay.add_overlay(&jump);
    view.set_content(Some(&overlay));

    let composer = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["card"])
        .spacing(4)
        .margin_top(4)
        .margin_bottom(16)
        .build();
    let entry = gtk::TextView::builder()
        .accepts_tab(false)
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(14)
        .right_margin(14)
        .top_margin(12)
        .bottom_margin(4)
        .css_classes(["inline"])
        .build();
    entry.update_property(&[gtk::accessible::Property::Label(&tr("Ask UFlinux AI…"))]);
    let placeholder = gtk::Label::builder()
        .label(tr("Ask UFlinux AI…"))
        .css_classes(["dim-label"])
        .margin_start(14)
        .margin_top(12)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Start)
        .can_target(false)
        .build();
    let edit = gtk::Overlay::builder()
        .child(
            &gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_height(true)
                .max_content_height(128)
                .child(&entry)
                .build(),
        )
        .build();
    edit.add_overlay(&placeholder);
    entry
        .buffer()
        .connect_changed(move |b| placeholder.set_visible(b.char_count() == 0));
    composer.append(&edit);
    let bar = gtk::Box::builder()
        .spacing(6)
        .margin_start(6)
        .margin_bottom(6)
        .margin_end(6)
        .build();
    let tools = catalog::button(&win, &entry);
    tools.add_css_class("flat");
    bar.append(&tools);
    let files = gtk::ToggleButton::builder()
        .icon_name("folder-saved-search-symbolic")
        .tooltip_text(tr("Search files"))
        .css_classes(["flat"])
        .build();
    files.set_visible(p.searchable());
    let hint = gtk::Label::builder()
        .label(tr("Search files"))
        .css_classes(["caption", "accent"])
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    files
        .bind_property("active", &hint, "visible")
        .sync_create()
        .build();
    bar.append(&files);
    bar.append(&hint);
    bar.append(&gtk::Box::builder().hexpand(true).build());
    let send = icon("go-up-symbolic", "Send");
    send.remove_css_class("flat");
    send.add_css_class("suggested-action");
    send.add_css_class("circular");
    bar.append(&send);
    composer.append(&bar);
    if p.provider == "ChatGPT" {
        let usage = gtk::Box::builder()
            .halign(gtk::Align::Center)
            .css_classes(["caption"])
            .build();
        usage.append(&gtk::Label::new(Some(&tr("Using ChatGPT plan"))));
        usage.append(&gtk::LinkButton::with_label(
            "https://chatgpt.com/settings/usage",
            &tr("Manage usage"),
        ));
        view.add_bottom_bar(&usage);
    }
    view.add_bottom_bar(&constrain(&composer));
    let sidebar = sidebar::Sidebar::new(&p);
    let split = adw::NavigationSplitView::builder()
        .min_sidebar_width(SIDEBAR_MIN)
        .max_sidebar_width(SIDEBAR_MAX)
        .sidebar(&adw::NavigationPage::new(&sidebar.view, &tr("Chats")))
        .content(&adw::NavigationPage::new(&view, &tr("UFlinux AI")))
        .show_content(true)
        .build();
    let bp = adw::Breakpoint::new(adw::BreakpointCondition::parse(COMPACT_WIDTH).unwrap());
    bp.add_setter(&split, "collapsed", Some(&true.to_value()));
    win.add_breakpoint(bp);
    let overlay = adw::ToastOverlay::new();
    overlay.set_child(Some(&split));
    win.set_content(Some(&overlay));
    let chat = Rc::new(Chat {
        window: win.downgrade(),
        application: app.clone(),
        profile: p,
        split,
        title,
        overlay,
        sidebar,
        thread,
        scroll,
        jump,
        entry,
        files,
        send,
        new,
        empty,
        follow: Cell::new(true),
        id: RefCell::new(glib::uuid_string_random().to_string()),
        pending: Default::default(),
        context: Default::default(),
        visible_turns: Default::default(),
        draft_new: Default::default(),
        earlier: gtk::Button::builder()
            .halign(gtk::Align::Center)
            .label(tr("Earlier messages"))
            .visible(false)
            .build(),
        drafts: Default::default(),
        pages: Default::default(),
        loading: Default::default(),
        seq: Default::default(),
    });
    chat.thread.append(&chat.earlier);
    chat.connect();
    chat.connect_sidebar();
    let shortcuts = gtk::ShortcutController::new();
    shortcuts.set_scope(gtk::ShortcutScope::Global);
    let actions = gio::SimpleActionGroup::new();
    for (name, keys) in [
        ("new", &["<Control>n"][..]),
        ("find", &["<Control>f"]),
        ("sidebar", &["F9"]),
    ] {
        let action = gio::SimpleAction::new(name, None);
        action.connect_activate(glib::clone!(
            #[weak]
            chat,
            move |_, _| match name {
                "new" => chat.fresh(),
                "find" => {
                    chat.split.set_show_content(false);
                    if chat.profile.history {
                        chat.sidebar.search.grab_focus();
                    } else {
                        chat.sidebar.enable.grab_focus();
                    }
                }
                _ => {
                    glib::idle_add_local_once(glib::clone!(
                        #[weak]
                        chat,
                        move || {
                            let Some(win) = chat.window.upgrade() else {
                                return;
                            };
                            // Move focus out of the navigation page before reparenting it.
                            gtk::prelude::GtkWindowExt::set_focus(&win, None::<&gtk::Widget>);
                            if win.current_breakpoint().is_some() {
                                chat.split.set_show_content(!chat.split.shows_content());
                            } else {
                                chat.split.set_show_content(true);
                                chat.split.set_collapsed(!chat.split.is_collapsed());
                            }
                            if chat.split.shows_content() {
                                chat.entry.grab_focus();
                            } else if chat.profile.history {
                                chat.sidebar.search.grab_focus();
                            }
                        }
                    ));
                }
            }
        ));
        actions.add_action(&action);
        for key in keys {
            shortcuts.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string(key),
                Some(gtk::NamedAction::new(&format!("chat.{name}"))),
            ));
        }
    }
    win.insert_action_group("chat", Some(&actions));
    win.add_controller(shortcuts);
    let watch = assistant::watch(glib::clone!(
        #[weak]
        win,
        #[weak]
        chat,
        move |_| {
            if Config::load().active() != Some(&chat.profile) {
                win.close()
            }
        }
    ));
    let cleared = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        .ok()
        .map(|b| {
            b.subscribe_to_signal(
                Some(BUS),
                Some(BUS),
                Some("HistoryChanged"),
                Some(PATH),
                None,
                gio::DBusSignalFlags::NONE,
                glib::clone!(
                    #[weak]
                    chat,
                    move |event| {
                        chat.refresh(false);
                        let (deleted,) = event.parameters.get::<(String,)>().unwrap_or_default();
                        if deleted.is_empty() {
                            chat.drafts.borrow_mut().clear();
                        }
                        if chat.profile.history
                            && (deleted.is_empty() || deleted == *chat.id.borrow())
                        {
                            chat.reset();
                            chat.fresh();
                        }
                    }
                ),
            )
        });
    let hold = RefCell::new(Some(app.hold()));
    win.connect_close_request(glib::clone!(
        #[strong]
        chat,
        move |_| {
            let _ = (&watch, &cleared);
            chat.cancel();
            hold.take();
            glib::Propagation::Proceed
        }
    ));
    win.present();
    chat.entry.grab_focus();
    chat
}
impl Chat {
    fn toast(&self, msg: &str) {
        self.overlay.add_toast(adw::Toast::new(msg))
    }
    fn busy(&self) -> bool {
        self.loading.get() || !self.pending.borrow().is_empty()
    }
    fn connect(self: &Rc<Self>) {
        self.new.connect_clicked(glib::clone!(
            #[weak(rename_to=c)]
            self,
            move |_| c.fresh()
        ));
        self.jump.connect_clicked(glib::clone!(
            #[weak(rename_to=c)]
            self,
            move |_| c.bottom()
        ));
        let adj = self.scroll.vadjustment();
        let last = Cell::new(0.);
        adj.connect_value_changed(glib::clone!(
            #[weak(rename_to=c)]
            self,
            move |a| {
                let near = a.upper() - a.page_size() - a.value() < 24.;
                if a.value() < last.replace(a.value()) || near {
                    c.follow.set(near);
                    c.jump.set_visible(!near)
                }
            }
        ));
        adj.connect_changed(glib::clone!(
            #[weak(rename_to=c)]
            self,
            move |_| {
                if c.follow.get() {
                    glib::idle_add_local_once(glib::clone!(
                        #[weak]
                        c,
                        move || if c.follow.get() {
                            c.bottom()
                        }
                    ));
                }
            }
        ));
        self.send.connect_clicked(glib::clone!(
            #[weak(rename_to=c)]
            self,
            move |_| if c.busy() { c.cancel() } else { c.submit() }
        ));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to=c)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, state| {
                if matches!(key, gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter)
                    && !state.contains(gtk::gdk::ModifierType::SHIFT_MASK)
                {
                    if !c.busy() {
                        c.submit()
                    }
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        ));
        self.entry.add_controller(keys);
    }
    fn bottom(&self) {
        let a = self.scroll.vadjustment();
        a.set_value(a.upper() - a.page_size());
        self.follow.set(true);
        self.jump.set_visible(false);
    }
    fn cancel(&self) {
        let id = self.pending.borrow().clone();
        if !id.is_empty() {
            self.send.set_sensitive(false);
            glib::spawn_future_local(async move {
                let _ = assistant::call(json!({"method":"cancel","id":id})).await;
            });
        }
    }
    fn lock(&self, loading: bool) {
        self.loading.set(loading);
        self.new.set_sensitive(!self.busy());
        self.entry.set_sensitive(!self.busy());
        self.files.set_sensitive(!self.busy());
        self.send.set_sensitive(!loading);
        self.sidebar.view.set_sensitive(!self.busy());
        self.send.set_icon_name(if self.busy() {
            "media-playback-stop-symbolic"
        } else {
            "go-up-symbolic"
        });
        self.send
            .set_tooltip_text(Some(&tr(if self.busy() { "Stop" } else { "Send" })));
    }
    fn draft(&self) -> Draft {
        Draft {
            text: input(&self.entry),
            offset: (!self.follow.get()).then_some(self.scroll.vadjustment().value()),
            files: self.files.is_active(),
            pages: self.pages.borrow().clone(),
        }
    }
    fn reset(&self) {
        while let Some(w) = self.thread.last_child() {
            if w == self.earlier {
                break;
            }
            self.thread.remove(&w);
        }
        self.earlier.set_visible(false);
        self.visible_turns.borrow_mut().clear();
        self.empty.set_visible(true);
        self.sidebar.enable.set_sensitive(true);
        self.sidebar.enable.set_tooltip_text(None);
        self.context.borrow_mut().clear();
        self.bottom();
    }
    fn fresh(&self) {
        if self.busy() {
            return;
        }
        if self.profile.history && !self.empty.is_visible() {
            self.drafts
                .borrow_mut()
                .insert(self.id.borrow().clone(), self.draft());
        }
        self.reset();
        self.id.replace(glib::uuid_string_random().to_string());
        self.title.set_title(&tr("New chat"));
        let draft = self.draft_new.take();
        self.entry.buffer().set_text(&draft.text);
        self.files.set_active(draft.files);
        self.pages.borrow_mut().clear();
        self.split.set_show_content(true);
        self.sidebar.unselect();
        self.entry.grab_focus();
    }
    fn question(&self, text: &str) -> gtk::Box {
        self.empty.set_visible(false);
        self.sidebar.enable.set_sensitive(false);
        self.sidebar
            .enable
            .set_tooltip_text(Some(&tr("Start a new chat to enable history")));
        let turn = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_top(6)
            .build();
        let label = gtk::Label::builder()
            .label(text)
            .selectable(true)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .margin_start(14)
            .margin_end(14)
            .margin_top(10)
            .margin_bottom(10)
            .xalign(0.)
            .build();
        let bubble = gtk::Box::builder()
            .halign(gtk::Align::End)
            .margin_start(30)
            .margin_bottom(6)
            .css_classes(["card"])
            .build();
        bubble.append(&label);
        turn.append(&bubble);
        self.thread.append(&turn);
        turn
    }
    fn remember(&self, turn: &gtk::Box, message: i64) {
        let mut visible = self.visible_turns.borrow_mut();
        visible.push_back((turn.clone(), message));
        if visible.len() > chats::PAGE {
            let (old, _) = visible.pop_front().unwrap();
            self.thread.remove(&old);
            self.earlier.set_visible(self.profile.history);
        }
    }
    fn submit(self: &Rc<Self>) {
        let text = input(&self.entry).trim().to_owned();
        if text.is_empty() {
            return;
        }
        if text.len() > 8192 {
            self.toast(&tr("Message is too long"));
            return;
        }
        if !self.pages.borrow().is_empty() {
            self.latest();
            self.toast(&tr("Review the latest messages before sending."));
            return;
        }
        let search = self.files.is_active();
        if search && text.starts_with(visual::PREFIX) {
            self.toast(&tr("Visual-only messages cannot search files"));
            return;
        }
        let id = glib::uuid_string_random().to_string();
        self.pending.replace(id.clone());
        self.lock(false);
        self.bottom();
        if self.empty.is_visible() {
            self.title.set_title(&chats::title(&text))
        }
        let turn = self.question(&text);
        let reply = Rc::new(Stream::new(&turn));
        self.entry.buffer().set_text("");
        self.files.set_active(false);
        let request = json!({"method":"chat","conversation":*self.id.borrow(),"id":id,"text":text,"history":*self.context.borrow(),"search_files":search});
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let listener = assistant::bus().await.ok().map(|bus| {
                bus.subscribe_to_signal(
                    Some(BUS),
                    Some(BUS),
                    Some("Event"),
                    Some(PATH),
                    None,
                    gio::DBusSignalFlags::NONE,
                    glib::clone!(
                        #[weak]
                        reply,
                        #[strong]
                        weak,
                        move |event| {
                            let Some(c) = weak.upgrade() else { return };
                            if let Some((id, raw)) = event.parameters.get::<(String, String)>()
                                && *c.pending.borrow() == id
                                && let Ok(v) = serde_json::from_str(&raw)
                                && let Some(w) = c.window.upgrade()
                            {
                                reply.event(w, id, v);
                            }
                        }
                    ),
                )
            });
            if weak.upgrade().is_none() {
                return;
            }
            let result = assistant::call(request)
                .await
                .and_then(|s| serde_json::from_str::<Value>(&s).map_err(|e| e.to_string()));
            drop(listener);
            if let Some(dialog) = reply.approval.take() {
                dialog.close();
            }
            reply.activity.finish(search);
            let Some(c) = weak.upgrade() else { return };
            c.pending.take();
            c.lock(false);
            match result {
                Ok(v) => {
                    let answer = v["answer"].as_str().or(v.as_str()).unwrap_or_default();
                    reply.answer.borrow_mut().render(answer);
                    if let Some(win) = c.window.upgrade() {
                        display::offer(&turn, &win, &text, reply.display.take())
                    }
                    sources::finish(
                        &turn,
                        answer,
                        serde_json::from_value(v["sources"].clone()).unwrap_or_default(),
                    );
                    c.remember(&turn, v["message"].as_i64().unwrap_or_default());
                    if c.profile.history {
                        c.refresh(false)
                    } else {
                        let mut pairs = c.context.borrow_mut();
                        pairs.push((text, answer.into()));
                        if pairs.len() > 12 {
                            pairs.remove(0);
                        }
                    }
                }
                Err(e) => {
                    c.remember(&turn, 0);
                    reply.answer.borrow_mut().plain(&e);
                    c.entry.buffer().set_text(&text);
                }
            }
            c.entry.grab_focus();
        });
    }
}
struct Stream {
    answer: RefCell<markdown::Reply>,
    activity: activity::Activity,
    approval: RefCell<Option<adw::AlertDialog>>,
    display: RefCell<Option<String>>,
    text: RefCell<String>,
    queued: std::cell::Cell<bool>,
}

impl Stream {
    fn new(thread: &gtk::Box) -> Self {
        let activity = activity::Activity::new(thread);
        let mut answer = markdown::Reply::new(thread);
        answer.plain(&tr("Thinking…"));
        Self {
            answer: RefCell::new(answer),
            activity,
            approval: Default::default(),
            display: Default::default(),
            text: Default::default(),
            queued: Default::default(),
        }
    }

    fn event(self: &Rc<Self>, win: adw::Window, id: String, v: Value) {
        if let Some(text) = v["text"].as_str() {
            self.text.borrow_mut().push_str(text);
            // At most one pending frame. Dropping this stream on completion
            // also invalidates the callback before it can replace the final reply.
            if !self.queued.replace(true) {
                let weak = Rc::downgrade(self);
                glib::timeout_add_local_once(std::time::Duration::from_millis(100), move || {
                    if let Some(stream) = weak.upgrade() {
                        stream.queued.set(false);
                        if !stream.text.borrow().is_empty() {
                            stream.answer.borrow_mut().stream(&stream.text.borrow());
                        }
                    }
                });
            }
        }
        if let Some(phase) = v["phase"].as_str() {
            self.text.borrow_mut().clear();
            self.answer.borrow_mut().plain(&tr(if phase == "searching" {
                "Searching approved files…"
            } else if phase == "summarizing" {
                "Summarizing results…"
            } else {
                "Checking results…"
            }));
        }
        if let Some(a) = v.get("activity") {
            self.text.borrow_mut().clear();
            self.answer.borrow_mut().plain(&tr("Working…"));
            if a["tool"] == "settings"
                && matches!(
                    a["operation"].as_str(),
                    Some("propose-resolution" | "display-modes")
                )
            {
                self.display.replace(Some(format!(
                    "{} {}",
                    a["target"].as_str().unwrap_or_default(),
                    a["value"].as_str().unwrap_or_default()
                )));
            }
            self.activity.step(&v, a, &tr("Running…"));
        }
        if let Some(outcome) = v["outcome"].as_str() {
            if let Some(dialog) = self.approval.take() {
                dialog.close();
            }
            let status = match outcome {
                "accepted" => tr("Request accepted"),
                "denied" => tr("Not approved"),
                "verified" => tr("Verified"),
                "unverified" => tr("Could not verify"),
                "proposed" => tr("Preview available"),
                "read" => tr("Checked"),
                _ => tr("Request failed"),
            };
            self.activity.step(&v, &v["request"], &status);
        }
        if let Some(detail) = v.get("confirm") {
            self.activity.step(&v, detail, &tr("Waiting for approval"));
            let tool = detail["tool"].as_str().unwrap_or("");
            let op = detail["operation"].as_str().unwrap_or("");
            let sharing = tools::DOMAINS
                .iter()
                .any(|d| d.name == tool && d.reads.contains(&op));
            let mut description = format!("{} · {}", tool.replace('-', " "), op.replace('-', " "));
            for key in ["target", "value"] {
                if key == "value" && detail["target"] == detail["value"] && tool == "audio" {
                    continue;
                }
                if let Some(value) = detail[key].as_str().filter(|v| !v.is_empty()) {
                    description.push('\n');
                    description.push_str(value);
                }
            }
            let heading = if sharing {
                tr("Share this information with your AI provider?")
            } else {
                tr("Allow this request?")
            };
            let confirm = adw::AlertDialog::builder()
                .heading(heading)
                .body(description)
                .body_use_markup(false)
                .build();
            confirm.add_response("deny", &tr("Deny"));
            confirm.add_response("allow", &tr("Allow once"));
            confirm.set_default_response(Some("deny"));
            confirm.set_close_response("deny");
            self.approval.replace(Some(confirm.clone()));
            let weak = Rc::downgrade(self);
            glib::spawn_future_local(async move {
                let response = confirm.clone().choose_future(Some(&win)).await;
                // The user already dismissed this dialog. Only resolve if
                // the worker is still waiting for this specific approval.
                let Some(stream) = weak.upgrade() else { return };
                if stream.approval.borrow().as_ref() != Some(&confirm) {
                    return;
                }
                stream.approval.take();
                drop(stream);
                let _=assistant::call(json!({"method":"resolve","id":id,"sequence":v["sequence"],"approved":response=="allow"})).await;
            });
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires an isolated graphical session and UFLINUX_SETTINGS_SCREENSHOTS"]
fn chat_layouts() {
    fn settle() {
        let main = glib::MainLoop::new(None, false);
        let timer = main.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(450), move || timer.quit());
        main.run();
    }
    let dir = std::path::PathBuf::from(std::env::var_os("UFLINUX_SETTINGS_SCREENSHOTS").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    adw::init().unwrap();
    let app = gio::Application::builder()
        .application_id("org.uflinux.TestChat")
        .build();
    app.register(gio::Cancellable::NONE).unwrap();
    let started = std::time::Instant::now();
    let chat = window(
        &app,
        Profile {
            provider: "Local".into(),
            chat: SPARK.into(),
            embedding: QWEN.into(),
            roots: vec!["/tmp/test".into()],
            text: true,
            ..Default::default()
        },
    );
    let win = chat.window.upgrade().unwrap();
    win.add_tick_callback(move |_, _| {
        println!("Chat first tick {:?}", started.elapsed());
        glib::ControlFlow::Break
    });
    let capture = |name: &str| {
        settle();
        let paint = gtk::WidgetPaintable::new(Some(&win));
        let snap = gtk::Snapshot::new();
        paint.snapshot(&snap, win.width() as f64, win.height() as f64);
        win.renderer()
            .unwrap()
            .render_texture(&snap.to_node().unwrap(), None)
            .save_to_png(dir.join(format!("{name}.png")))
            .unwrap();
    };
    adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceLight);
    chat.sidebar.example();
    capture("new");
    chat.sidebar.highlight();
    chat.title.set_title("Rainfall on the summit trail");
    let turn = chat.question("Can you compare the rainfall along the trail this week?");
    let answer = "The trail was wettest on **Tuesday**, with 32 mm of rain. Thursday was the driest day.\n\n```uf-bars\nDaily rainfall (mm)\nMonday | 15\nTuesday | 32\nWednesday | 21\nThursday | 8\n```";
    markdown::Reply::new(&turn).render(answer);
    sources::finish(
        &turn,
        answer,
        vec![chats::Source {
            path: "/home/alex/Documents/weather.csv".into(),
            part: 0,
            image: false,
            stamp: "".into(),
            excerpt: "Monday, 15".into(),
        }],
    );
    capture("light");
    adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
    capture("dark");
    win.set_default_size(420, 600);
    capture("compact");
    assert!(chat.split.is_collapsed());
    chat.split.set_show_content(false);
    capture("compact-history");
    win.set_default_size(960, 680);
    chat.split.set_show_content(true);
    settle();
    settle();
    crate::ai_wizard::show(&win, None, str::to_string, |_| {
        panic!("Preview must not configure an account")
    });
    capture("setup");
    fn find<T: IsA<gtk::Widget> + Clone>(w: &gtk::Widget, pred: fn(&T) -> bool) -> Option<T> {
        if let Some(t) = w.downcast_ref::<T>()
            && pred(t)
        {
            return Some(t.clone());
        }
        let mut next = w.first_child();
        while let Some(c) = next {
            if let Some(t) = find(&c, pred) {
                return Some(t);
            }
            next = c.next_sibling();
        }
        None
    }
    let cloud = find::<adw::ActionRow>(win.upcast_ref(), |row| row.title() == "Cloud").unwrap();
    adw::prelude::ActionRowExt::activate(&cloud);
    settle();
    let provider =
        find::<adw::ComboRow>(win.upcast_ref(), |row| row.title() == "Chat provider").unwrap();
    for name in ["OpenAI", "ChatGPT"] {
        provider.set_selected(CLOUD.iter().position(|v| *v == name).unwrap() as u32);
        capture(name);
        let login = find::<adw::ActionRow>(win.upcast_ref(), |row| {
            row.title() == "Sign in with ChatGPT"
        })
        .unwrap();
        assert_eq!(login.is_visible(), name == "ChatGPT");
    }
    win.close();
}
