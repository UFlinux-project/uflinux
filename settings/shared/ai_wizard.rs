//! One provider setup flow for the live session, first boot and Settings.
const fn mark(s: &str) -> &str {
    s
}

// xgettext cannot see literals inside glib::clone! callbacks.
const LOCAL_GPU: &str = mark("Run privately on this GPU with Vulkan");
const LOCAL_REQUIREMENTS: &str = mark(
    "This system doesn’t meet the hardware requirements for local AI. Vulkan and at least 4 GiB of GPU memory are required.",
);
const SIGN_IN_BROWSER: &str = mark("Finish signing in with ChatGPT in your browser…");
const CHATGPT_PLAN: &str = mark("Using ChatGPT plan");
const INVALID_PROFILE: &str = mark("Check the selected models and server addresses.");
const REPLACE_TITLE: &str = mark("Replace this chat connection?");
const REPLACE_DESCRIPTION: &str = mark(
    "Changing the provider, account or chat model clears saved chats and resets folder permissions.",
);

use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::json;
use settings_core::ai::*;
use std::{
    io::Write,
    process::{Command, Stdio},
    rc::Rc,
};

pub async fn helper(mode: &'static str, input: serde_json::Value) -> Result<String, String> {
    gio::spawn_blocking(move || {
        let mut child = Command::new(SERVICE)
            .arg(mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .map_err(|e| e.to_string())?;
        let result = child.wait_with_output().map_err(|e| e.to_string())?;
        if result.status.success() {
            Ok(String::from_utf8_lossy(&result.stdout).into_owned())
        } else {
            Err(String::from_utf8_lossy(&result.stderr)
                .lines()
                .last()
                .unwrap_or("Setup failed")
                .to_string())
        }
    })
    .await
    .map_err(|_| "Setup failed".to_string())?
}
async fn configure_local(
    input: serde_json::Value,
    status: &gtk::Label,
    cancel: &gtk::Button,
) -> Result<(), String> {
    package().await?;
    // Release any resident model before the two hardware tests.
    if settings_core::assistant::call(json!({"method":"shutdown"}))
        .await
        .is_ok()
    {
        glib::timeout_future(std::time::Duration::from_millis(650)).await;
    }
    let child = gio::Subprocess::newv(
        &[SERVICE.as_ref(), "--configure".as_ref()],
        gio::SubprocessFlags::STDIN_PIPE | gio::SubprocessFlags::STDERR_PIPE,
    )
    .map_err(|e| e.to_string())?;
    let input_pipe = child.stdin_pipe().unwrap();
    input_pipe
        .write_all_future(input.to_string(), glib::Priority::DEFAULT)
        .await
        .map_err(|(_, e)| e.to_string())?;
    input_pipe
        .close_future(glib::Priority::DEFAULT)
        .await
        .map_err(|e| e.to_string())?;
    let lines = gio::DataInputStream::new(&child.stderr_pipe().unwrap());
    let handler = cancel.connect_clicked(glib::clone!(
        #[weak]
        child,
        move |_| child.force_exit()
    ));
    cancel.set_visible(true);
    let mut last = String::new();
    while let Ok(Some(line)) = lines.read_line_future(glib::Priority::DEFAULT).await {
        last = String::from_utf8_lossy(&line).into_owned();
        status.set_text(&last);
    }
    let result = child.wait_check_future().await;
    cancel.disconnect(handler);
    cancel.set_visible(false);
    result.map_err(|e| {
        if last.is_empty() || last.ends_with('%') {
            e.to_string()
        } else {
            last
        }
    })
}

async fn package() -> Result<(), String> {
    if std::path::Path::new(LOCAL).is_file() {
        return Ok(());
    }
    let b = gio::bus_get_future(gio::BusType::System)
        .await
        .map_err(|e| e.to_string())?;
    let interface = "org.uflinux.Software.System1";
    let body = json!({"kind":"apk","packages":[PACKAGE]}).to_string();
    b.call_future(
        Some(interface),
        "/org/uflinux/Software/System",
        interface,
        "InstallOfficial",
        Some(&(body,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        120000,
    )
    .await
    .map_err(|e| e.to_string())?;
    for _ in 0..300 {
        if std::path::Path::new(LOCAL).is_file() {
            return Ok(());
        }
        glib::timeout_future(std::time::Duration::from_secs(1)).await;
    }
    Err("Unable to install the UFlinux AI package. Check Software for details.".into())
}
use std::cell::{Cell, RefCell};
struct Form {
    previous: Option<Profile>,
    mode: Cell<&'static str>,
    ready: Cell<bool>,
    install: bool,
    vendor: adw::ComboRow,
    server: adw::EntryRow,
    key: adw::PasswordEntryRow,
    chat: adw::EntryRow,
    sign_in: adw::ActionRow,
    account: adw::ComboRow,
    models: RefCell<Vec<String>>,
    oauth: RefCell<String>,
    search: adw::PreferencesGroup,
    source: adw::ComboRow,
    choices: RefCell<Vec<&'static str>>,
    other: adw::EntryRow,
    embed: adw::EntryRow,
    second: adw::PasswordEntryRow,
    status: gtk::Label,
    button: gtk::Button,
}
fn address(row: &adw::EntryRow, name: &str) {
    row.set_text("");
    row.set_visible(true);
    row.set_title(match name {
        "Amazon Bedrock" => "AWS region",
        "Vertex AI" => "Vertex project and location URL",
        "Azure AI Foundry" => "Foundry resource URL",
        "Azure OpenAI" => "Azure OpenAI resource URL",
        "Remote" => "API base URL including /v1",
        _ => {
            row.set_visible(false);
            ""
        }
    });
}
impl Form {
    fn provider(&self) -> &'static str {
        if self.mode.get() == "Cloud" {
            CLOUD[self.vendor.selected() as usize]
        } else {
            self.mode.get()
        }
    }
    fn select(&self, mode: &'static str) {
        self.mode.set(mode);
        let name = self.provider();
        let (model, embedding) = models(name).unwrap_or_default();
        let cloud = mode == "Cloud";
        let previous = self.previous.as_ref().filter(|p| p.provider == name);
        self.vendor.set_visible(cloud);
        address(&self.server, name);
        self.key.set_visible(!matches!(name, "Local" | "ChatGPT"));
        self.key.set_text("");
        self.key.set_title(if name == "Copilot" {
            "Copilot session token"
        } else if previous.is_some() {
            "API key · leave blank to reuse"
        } else {
            "API key or access token"
        });
        self.sign_in.set_visible(name == "ChatGPT");
        self.account.set_visible(false);
        self.oauth.borrow_mut().clear();
        self.models.borrow_mut().clear();
        self.chat.set_visible(name != "ChatGPT");
        self.chat.set_editable(mode != "Local");
        self.chat.set_text(model);
        if let Some(p) = previous {
            self.server.set_text(&p.server);
            self.chat.set_text(&p.chat);
            if name == "ChatGPT" {
                self.account
                    .set_model(Some(&gtk::StringList::new(&[&p.chat])));
                self.models.borrow_mut().push(p.chat.clone());
                self.account.set_visible(true);
            }
        }
        let mut ids = Vec::new();
        if !cloud || !embedding.is_empty() {
            ids.push("same")
        }
        if cloud {
            ids.push("skip");
            ids.extend(EMBEDDERS.iter().copied().filter(|e| *e != name));
        }
        let labels: Vec<_> = ids
            .iter()
            .map(|s| match *s {
                "same" => "Same provider",
                "skip" => "Skip for now",
                s => s,
            })
            .collect();
        let selected = previous
            .and_then(|p| {
                ids.iter().position(|v| {
                    *v == if p.chat_only {
                        "skip"
                    } else if p.embedding_provider.is_empty() {
                        "same"
                    } else {
                        &p.embedding_provider
                    }
                })
            })
            .unwrap_or_default();
        self.choices.replace(ids);
        self.source.set_model(Some(&gtk::StringList::new(&labels)));
        self.source.set_selected(selected as u32);
        self.source.set_visible(cloud);
        self.search.set_visible(mode != "Local");
        self.embedding();
        if let Some(p) = previous {
            self.other.set_text(&p.embedding_server);
            self.embed.set_text(&p.embedding);
        }
        self.button.set_label(if mode != "Local" {
            "Test and connect"
        } else if self.install {
            mark("Install with UFlinux")
        } else {
            mark("Download and test")
        });
    }
    fn chosen(&self) -> &'static str {
        self.choices
            .borrow()
            .get(self.source.selected() as usize)
            .copied()
            .unwrap_or("skip")
    }
    fn embedding(&self) {
        let provider = self.provider();
        let selection = self.chosen();
        let embedder = if selection == "same" {
            provider
        } else {
            selection
        };
        self.embed.set_visible(selection != "skip");
        self.embed.set_editable(embedder != "Local");
        self.embed.set_text(embedding_model(embedder));
        self.second.set_text("");
        self.second
            .set_visible(!matches!(selection, "same" | "skip" | "Local"));
        address(&self.other, selection);
        if provider == "Remote" {
            self.other
                .set_title("Embedding URL on this server (optional)");
            self.other.set_visible(true)
        }
        self.search.set_description(Some(match embedder{
        "Local"=>"Download Qwen3 VL and its vision projector. Search stays local. Matched names and excerpts go to your chat provider.",
        "skip"=>"Chat is available without file search. You can connect a search model later.",
        _=>"Test text and image search with a sample. Choose folders and sharing permissions in Settings after setup."
    }));
        self.status
            .set_text(if embedder == "Local" && !self.ready.get() {
                "Local AI requires Vulkan and at least 4 GiB of GPU memory."
            } else if provider == "Local" {
                "UFlinux AI package · Spark X2.6 and Qwen3 VL · 4.4 GB download"
            } else if provider == "ChatGPT" {
                "Your ChatGPT plan or credits cover eligible requests. Usage limits may apply."
            } else {
                ""
            });
        self.validate();
    }
    fn validate(&self) {
        self.button.set_sensitive(
            models(self.provider()).is_some()
                && (self.provider() != "ChatGPT" || !self.models.borrow().is_empty())
                && (self.ready.get() || self.chosen() != "Local" && self.provider() != "Local"),
        );
    }
    fn profile(&self) -> Profile {
        let name = self.provider();
        let selected = self.chosen();
        Profile {
            provider: name.into(),
            server: self.server.text().trim().into(),
            embedding_server: self.other.text().trim().into(),
            chat: if name == "ChatGPT" {
                self.models
                    .borrow()
                    .get(self.account.selected() as usize)
                    .cloned()
                    .unwrap_or_default()
            } else {
                self.chat.text().trim().into()
            },
            chat_only: selected == "skip",
            embedding_provider: if matches!(selected, "same" | "skip") {
                String::new()
            } else {
                selected.into()
            },
            embedding: self.embed.text().trim().into(),
            text: name == "Local",
            images: name == "Local",
            ..Default::default()
        }
    }
}
pub fn show(
    parent: &impl IsA<gtk::Widget>,
    password: Option<String>,
    tr: impl Fn(&str) -> String + Copy + 'static,
    done: impl Fn(Setup) + 'static,
) {
    let install = password.is_some();
    let dialog = adw::Dialog::builder()
        .title(tr(mark("Set up UFlinux AI")))
        .content_width(520)
        .content_height(660)
        .build();
    let nav = adw::NavigationView::new();
    dialog.set_child(Some(&nav));
    let intro = adw::ToolbarView::new();
    intro.add_top_bar(&adw::HeaderBar::new());
    let start = adw::PreferencesPage::new();
    let choices = adw::PreferencesGroup::builder()
        .title(tr("Where should AI run?"))
        .description(tr(
            "Connect a chat model, then choose how to search approved files.",
        ))
        .build();
    start.add(&choices);
    intro.set_content(Some(&start));
    nav.add(&adw::NavigationPage::new(&intro, &tr("Set up UFlinux AI")));
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    let page = adw::PreferencesPage::new();
    let next = adw::NavigationPage::new(&view, &tr("Connection"));
    let previous = if install {
        None
    } else {
        Config::load().profile
    };
    let vendor = adw::ComboRow::builder()
        .title(tr("Chat provider"))
        .model(&gtk::StringList::new(CLOUD))
        .enable_search(true)
        .selected(
            previous
                .as_ref()
                .and_then(|p| CLOUD.iter().position(|v| *v == p.provider))
                .unwrap_or_default() as u32,
        )
        .build();
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_bind(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        let name = item
            .item()
            .and_downcast::<gtk::StringObject>()
            .unwrap()
            .string();
        let active = models(&name).is_some();
        item.set_selectable(active);
        item.set_activatable(active);
        item.set_child(Some(
            &gtk::Label::builder()
                .xalign(0.)
                .sensitive(active)
                .label(if active {
                    name.to_string()
                } else {
                    format!("{name} · Search only")
                })
                .build(),
        ));
    });
    vendor.set_list_factory(Some(&factory));
    let f = Rc::new(Form {
        previous,
        install,
        mode: Cell::new("Cloud"),
        ready: Cell::new(false),
        vendor,
        server: adw::EntryRow::new(),
        key: adw::PasswordEntryRow::new(),
        chat: adw::EntryRow::builder().title(tr("Chat model")).build(),
        sign_in: adw::ActionRow::builder()
            .activatable(true)
            .title(tr("Sign in with ChatGPT"))
            .subtitle(tr("Continue in your browser"))
            .build(),
        account: adw::ComboRow::builder().title(tr("ChatGPT model")).build(),
        models: Default::default(),
        oauth: Default::default(),
        choices: Default::default(),
        search: adw::PreferencesGroup::builder()
            .title(tr("File search"))
            .build(),
        source: adw::ComboRow::builder()
            .title(tr("Search provider"))
            .build(),
        other: adw::EntryRow::new(),
        embed: adw::EntryRow::builder()
            .title(tr("Text and image embedding model"))
            .build(),
        second: adw::PasswordEntryRow::builder()
            .title(tr("Search API key or token"))
            .build(),
        status: gtk::Label::builder()
            .wrap(true)
            .xalign(0.)
            .selectable(true)
            .build(),
        button: gtk::Button::builder()
            .css_classes(["pill", "suggested-action"])
            .build(),
    });
    f.sign_in
        .add_suffix(&gtk::Image::from_icon_name("adw-external-link-symbolic"));
    let connect = adw::PreferencesGroup::builder()
        .title(tr("Chat"))
        .description(tr(
            "Test a short message and a tool call. Credentials stay in the login keyring.",
        ))
        .build();
    connect.add(&f.vendor);
    connect.add(&f.server);
    connect.add(&f.sign_in);
    connect.add(&f.account);
    connect.add(&f.chat);
    connect.add(&f.key);
    page.add(&connect);
    f.search.add(&f.source);
    f.search.add(&f.other);
    f.search.add(&f.embed);
    f.search.add(&f.second);
    page.add(&f.search);
    let cancel = gtk::Button::builder()
        .label(tr("Cancel"))
        .visible(false)
        .css_classes(["flat"])
        .build();
    let footer = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_start(20)
        .margin_end(20)
        .margin_bottom(16)
        .build();
    footer.append(&f.status);
    footer.append(&f.button);
    footer.append(&cancel);
    view.add_bottom_bar(&footer);
    view.set_content(Some(&page));
    for (mode, desc, icon) in [
        (
            "Cloud",
            "Sign in or connect with an API key",
            "weather-overcast-symbolic",
        ),
        (
            "Remote",
            "Use your OpenAI-compatible server",
            "network-server-symbolic",
        ),
        ("Local", "Checking Vulkan support…", "computer-symbolic"),
    ] {
        let row = adw::ActionRow::builder()
            .title(tr(mode))
            .subtitle(tr(desc))
            .activatable(true)
            .sensitive(mode != "Local")
            .build();
        row.add_prefix(&gtk::Image::from_icon_name(icon));
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        row.connect_activated(glib::clone!(
            #[weak]
            nav,
            #[strong]
            next,
            #[strong]
            f,
            move |_| {
                f.select(mode);
                next.set_title(&tr(mode));
                nav.push(&next);
            }
        ));
        choices.add(&row);
        if mode == "Local" {
            glib::spawn_future_local(glib::clone!(
                #[weak]
                f,
                async move {
                    let ok = helper("--probe", json!({})).await.is_ok();
                    f.ready.set(ok);
                    row.set_sensitive(ok);
                    row.set_subtitle(&tr(if ok { LOCAL_GPU } else { LOCAL_REQUIREMENTS }));
                    if f.chosen() == "Local" {
                        f.embedding()
                    }
                }
            ));
        }
    }
    f.vendor.connect_selected_notify(glib::clone!(
        #[weak]
        f,
        move |_| f.select("Cloud")
    ));
    f.source.connect_selected_notify(glib::clone!(
        #[weak]
        f,
        move |_| f.embedding()
    ));
    f.sign_in.connect_activated(glib::clone!(
        #[weak]
        f,
        #[weak]
        view,
        #[weak]
        next,
        move |_| {
            view.set_sensitive(false);
            next.set_can_pop(false);
            f.status.set_text(&tr(SIGN_IN_BROWSER));
            glib::spawn_future_local(glib::clone!(
                #[weak]
                f,
                async move {
                    let result = helper("--sign-in", json!({})).await.and_then(|r| {
                        serde_json::from_str::<serde_json::Value>(&r).map_err(|e| e.to_string())
                    });
                    view.set_sensitive(true);
                    next.set_can_pop(true);
                    match result {
                        Ok(r) => {
                            let choices: Vec<(String, String)> =
                                serde_json::from_value(r["models"].clone()).unwrap_or_default();
                            let labels =
                                choices.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>();
                            f.account.set_model(Some(&gtk::StringList::new(&labels)));
                            f.account.set_visible(!choices.is_empty());
                            f.models
                                .replace(choices.into_iter().map(|(s, _)| s).collect());
                            f.oauth
                                .replace(r["key"].as_str().unwrap_or_default().into());
                            f.status.set_text(&tr(CHATGPT_PLAN));
                            f.validate();
                        }
                        Err(e) => f.status.set_text(&e),
                    }
                }
            ));
        }
    ));
    let done = Rc::new(done);
    f.button.connect_clicked(glib::clone!(#[weak]f,#[weak]dialog,#[weak]next,#[weak]page,move |_|{
        let profile=f.profile();
        if !profile.valid(){f.status.set_text(&tr(INVALID_PROFILE));return}
        let key=if profile.provider=="ChatGPT"{f.oauth.borrow().clone()}else{f.key.text().trim().to_owned()};
        let reuse=key.is_empty() && f.previous.as_ref().is_some_and(|p|p.provider==profile.provider && p.server==profile.server && p.chat==profile.chat);
        let input=json!({"profile":profile,"password":password.as_deref().unwrap_or(""),"key":key,"embedding_key":f.second.text().trim(),"reuse":reuse});
        let warn=f.previous.is_some() && !reuse;
        let win=dialog.root().and_downcast::<gtk::Window>();
        glib::spawn_future_local(glib::clone!(#[strong]done,#[strong]cancel,async move{
            if warn{
                let alert=adw::AlertDialog::builder().heading(tr(REPLACE_TITLE)).body(tr(REPLACE_DESCRIPTION)).build();
                alert.add_response("cancel",&tr("Cancel"));
                alert.add_response("continue",&tr("Continue"));
                alert.set_response_appearance("continue",adw::ResponseAppearance::Destructive);
                if alert.choose_future(win.as_ref()).await!="continue"{return}
            }
            dialog.set_can_close(false);next.set_can_pop(false);page.set_sensitive(false);f.button.set_sensitive(false);
            f.status.set_text(&tr(if profile.local_embeddings()&&!install{"Installing models and testing this GPU…"}else{"Checking your configuration…"}));
            let result:Result<Setup,String>=async{
                if install{return serde_json::from_str(&helper("--seal",input).await?).map_err(|_|"Unable to protect credentials".to_string())}
                if profile.local_embeddings(){configure_local(input,&f.status,&cancel).await?;}else{helper("--configure",input).await?;}
                Ok(Setup{config:Config::load(),sealed:String::new()})
            }.await;
            dialog.set_can_close(true);next.set_can_pop(true);page.set_sensitive(true);f.button.set_sensitive(true);
            match result{Ok(setup)=>{f.key.set_text("");f.second.set_text("");f.oauth.take();dialog.close();done(setup)},Err(e)=>f.status.set_text(&e)}
        }));
    }));
    dialog.present(Some(parent));
}
