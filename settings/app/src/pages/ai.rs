use super::mark;
use crate::ai_wizard;
use crate::widgets::tr;
use adw::prelude::*;
use serde_json::json;
use settings_core::{ai::*, assistant};

// xgettext cannot see literals inside glib::clone! callbacks.
const HISTORY_TITLE: &str = mark("Turn off chat history?");
const HISTORY_DESCRIPTION: &str = mark(
    "New conversations will be temporary. You can keep saved chats hidden until you enable history again or delete them permanently.",
);
const KEEP_CHATS: &str = mark("Keep chats");
const DELETE_CHATS: &str = mark("Delete all chats");
const FOLDER_LIMIT: &str = mark("Select a visible folder. Up to 64 folders are supported.");
const DELETE_TITLE: &str = mark("Delete all saved chats?");
const DELETE_WARNING: &str = mark("This cannot be undone.");

fn action(title: &str, icon: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(title)
        .activatable(true)
        .use_markup(false)
        .build();
    row.add_suffix(&gtk::Image::from_icon_name(icon));
    row
}
fn commit(root: &gtk::Box, config: Config, refresh: bool) {
    if let Err(e) = config.save() {
        root.append(&gtk::Label::new(Some(&e.to_string())));
        return;
    }
    page(root);
    glib::spawn_future_local(async move {
        assistant::notify().await;
        if refresh && config.active().is_some() {
            glib::timeout_future(std::time::Duration::from_millis(1100)).await;
            if Config::load() == config {
                let _ = assistant::call(json!({"method":"refresh"})).await;
            }
        }
    });
}
pub fn page(root: &gtk::Box) {
    while let Some(w) = root.first_child() {
        root.remove(&w);
    }
    let config = Config::load();
    let group = adw::PreferencesGroup::builder()
        .title(tr("UFlinux AI"))
        .build();
    root.append(&group);
    let enabled = adw::SwitchRow::builder()
        .title(tr("Enable AI"))
        .active(config.enabled)
        .subtitle(tr(
            "Show chat and semantic search on the desktop and in Files",
        ))
        .build();
    enabled.add_prefix(&gtk::Image::from_icon_name("tools-wizard"));
    group.add(&enabled);
    enabled.connect_active_notify(glib::clone!(
        #[weak]
        root,
        move |row| {
            let mut c = Config::load();
            c.enabled = row.is_active();
            commit(&root, c, false);
        }
    ));
    if !config.enabled {
        return;
    }
    let setup = action(
        &if config.active().is_some() {
            tr("Change provider")
        } else {
            tr("Set up AI")
        },
        "go-next-symbolic",
    );
    setup.set_subtitle(
        config
            .active()
            .map_or("Choose Cloud, Remote or Local", |p| &p.provider),
    );
    setup.connect_activated(glib::clone!(
        #[weak]
        root,
        move |row| {
            ai_wizard::show(
                row,
                None,
                |s| tr(s).to_string(),
                glib::clone!(
                    #[weak]
                    root,
                    move |s| commit(&root, s.config, false)
                ),
            );
        }
    ));
    group.add(&setup);
    let Some(p) = config.active() else { return };
    let chat = action(&tr("Open chat"), "tools-wizard");
    chat.connect_activated(|_| assistant::open(true));
    if p.plain_chat {
        chat.set_subtitle(&tr("Text chat only · this model could not call tools"));
    }
    group.add(&chat);
    if p.provider == "ChatGPT" {
        let usage = action(&tr("Manage usage"), "adw-external-link-symbolic");
        usage.set_subtitle(&tr("Using ChatGPT plan"));
        usage.connect_activated(|row| {
            gtk::UriLauncher::new("https://chatgpt.com/settings/usage").launch(
                row.root().and_downcast::<gtk::Window>().as_ref(),
                gio::Cancellable::NONE,
                |_| {},
            )
        });
        group.add(&usage);
    }
    let folders=adw::PreferencesGroup::builder().title(tr("Semantic search")).description(if p.local(){
        tr("Search approved folders on this device. Hidden files are skipped.")
    }else if p.chat_only{
        tr("Choose a search provider to let chat, Files and desktop search find approved files by meaning.")
    }else{
        format!("{} processes searches and approved content. {} receives matching filenames and text excerpts in chat.",p.embedder(),p.provider).into()
    }).build();
    root.append(&folders);
    if p.chat_only {
        let configure = action(&tr("Set up file search"), "go-next-symbolic");
        configure.connect_activated(glib::clone!(
            #[weak]
            setup,
            move |_| adw::prelude::ActionRowExt::activate(&setup)
        ));
        folders.add(&configure);
    }
    let history=adw::PreferencesGroup::builder().title(tr("Privacy")).description(tr("History stays on this device until you delete it or change the chat provider, account or model.")).build();
    root.append(&history);
    for (i, (title, on)) in [
        (&tr("Text and documents"), p.text),
        (&tr("Images"), p.images),
        (&tr("Save chat history on this device"), p.history),
    ]
    .into_iter()
    .enumerate()
    {
        let row = adw::SwitchRow::builder()
            .title(title.as_str())
            .active(on)
            .use_markup(false)
            .build();
        if i < 2 {
            if p.chat_only {
                continue;
            }
            if !p.local() {
                let location = if p.embedding_provider.is_empty() {
                    &p.server
                } else {
                    &p.embedding_server
                };
                row.set_subtitle(&format!(
                    "Allow {} {} to index and {} to receive matches",
                    p.embedder(),
                    location,
                    p.provider
                ));
            }
            folders.add(&row);
        } else {
            history.add(&row);
        }
        row.connect_active_notify(glib::clone!(
            #[weak]
            root,
            move |row| {
                let mut c = Config::load();
                let Some(p) = c.profile.as_mut() else { return };
                *match i {
                    0 => &mut p.text,
                    1 => &mut p.images,
                    _ => &mut p.history,
                } = row.is_active();
                if i == 2 && !row.is_active() {
                    let win = root.root().and_downcast::<gtk::Window>();
                    row.set_sensitive(false);
                    glib::spawn_future_local(glib::clone!(
                        #[weak]
                        root,
                        async move {
                            let dialog = adw::AlertDialog::builder()
                                .heading(tr(HISTORY_TITLE))
                                .body(tr(HISTORY_DESCRIPTION))
                                .build();
                            dialog.add_response("cancel", &tr("Cancel"));
                            dialog.add_response("keep", &tr(KEEP_CHATS));
                            dialog.add_response("delete", &tr(DELETE_CHATS));
                            dialog.set_response_appearance(
                                "delete",
                                adw::ResponseAppearance::Destructive,
                            );
                            dialog.set_close_response("cancel");
                            match dialog.choose_future(win.as_ref()).await.as_str() {
                                "keep" => {}
                                "delete" => {
                                    if let Err(e) =
                                        assistant::call(json!({"method":"clear-history"})).await
                                    {
                                        page(&root);
                                        root.append(&gtk::Label::new(Some(&e)));
                                        return;
                                    }
                                }
                                _ => {
                                    page(&root);
                                    return;
                                }
                            }
                            commit(&root, c, false);
                        }
                    ));
                    return;
                }
                commit(&root, c, i < 2);
            }
        ));
    }
    if !p.chat_only {
        for path in &p.roots {
            let row = action(&path.display().to_string(), "list-remove-symbolic");
            row.set_tooltip_text(Some(&tr("Remove this folder from AI search")));
            let path = path.clone();
            row.connect_activated(glib::clone!(
                #[weak]
                root,
                move |_| {
                    let mut c = Config::load();
                    if let Some(p) = &mut c.profile {
                        p.roots.retain(|r| r != &path);
                        commit(&root, c, true);
                    }
                }
            ));
            folders.add(&row);
        }
        let add = action(&tr("Add folder"), "list-add-symbolic");
        add.connect_activated(glib::clone!(
            #[weak]
            root,
            move |row| {
                let win = root.root().and_then(|w| w.downcast::<gtk::Window>().ok());
                glib::spawn_future_local(glib::clone!(
                    #[weak]
                    root,
                    #[weak]
                    row,
                    async move {
                        if let Ok(folder) = gtk::FileDialog::new()
                            .select_folder_future(win.as_ref())
                            .await
                            && let Some(path) = folder.path().and_then(|f| f.canonicalize().ok())
                        {
                            let mut c = Config::load();
                            if let Some(p) = &mut c.profile {
                                if path.parent().is_none()
                                    || path
                                        .components()
                                        .any(|c| c.as_os_str().as_encoded_bytes().starts_with(b"."))
                                    || p.roots.len() >= 64
                                {
                                    row.set_subtitle(&tr(FOLDER_LIMIT));
                                    return;
                                }
                                if !p.roots.contains(&path) {
                                    p.roots.push(path);
                                    commit(&root, c, true);
                                }
                            }
                        }
                    }
                ));
            }
        ));
        folders.add(&add);
    }
    for (group, title, method, icon) in [
        (
            &folders,
            &tr("Refresh index"),
            "refresh",
            "view-refresh-symbolic",
        ),
        (
            &history,
            &tr("Clear chat history"),
            "clear-history",
            "edit-clear-all-symbolic",
        ),
    ] {
        if method == "refresh" && !p.searchable() {
            continue;
        }
        let row = action(title, icon);
        row.connect_activated(move |row| {
            row.set_sensitive(false);
            row.set_subtitle(&tr("Working…"));
            glib::spawn_future_local(glib::clone!(
                #[weak]
                row,
                async move {
                    if method == "clear-history" {
                        let win = row.root().and_downcast::<gtk::Window>();
                        let alert = adw::AlertDialog::builder()
                            .heading(tr(DELETE_TITLE))
                            .body(tr(DELETE_WARNING))
                            .build();
                        alert.add_response("cancel", &tr("Cancel"));
                        alert.add_response("delete", &tr(DELETE_CHATS));
                        alert.set_response_appearance(
                            "delete",
                            adw::ResponseAppearance::Destructive,
                        );
                        if alert.choose_future(win.as_ref()).await != "delete" {
                            row.set_sensitive(true);
                            row.set_subtitle("");
                            return;
                        }
                    }
                    let info = match assistant::call(json!({"method":method})).await {
                        Ok(n) if method == "refresh" => format!("{n} files updated"),
                        Ok(_) => "History cleared".into(),
                        Err(e) => e,
                    };
                    row.set_subtitle(&info);
                    row.set_sensitive(true);
                }
            ));
        });
        group.add(&row);
    }
    let reset = action(&tr("Disconnect provider"), "system-log-out-symbolic");
    reset.connect_activated(glib::clone!(
        #[weak]
        root,
        move |row| {
            glib::spawn_future_local(glib::clone!(
                #[weak]
                root,
                #[weak]
                row,
                async move {
                    match ai_wizard::helper("--forget", json!({})).await {
                        Ok(_) => commit(
                            &root,
                            Config {
                                enabled: true,
                                profile: None,
                            },
                            false,
                        ),
                        Err(e) => row.set_subtitle(&e),
                    }
                }
            ));
        }
    ));
    history.add(&reset);
}
