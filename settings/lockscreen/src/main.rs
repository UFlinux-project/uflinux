//! UFlinux greeter and Wayland session locker. There is deliberately no D-Bus
//! application activation or remote unlock interface.
mod auth;
#[path = "../../shared/live_theme.rs"]
mod live_theme;
mod network;
mod screen;

use adw::prelude::*;
use gtk::{Align, Box as Column, Orientation::Vertical};
use settings_core::{files, greeter, users::User};
use std::{
    cell::{Cell, RefCell},
    fs,
    rc::Rc,
    time::{Duration, Instant},
};
use uflinux_locale::Language;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Local,
    Remote,
    Lock,
    Preview,
}

fn options(args: &[String]) -> Option<(Mode, bool)> {
    match args {
        [a] if a == "--lock" => Some((Mode::Lock, false)),
        [a] if a == "--greeter" => Some((Mode::Local, greeter::Policy::load().hide_accounts)),
        [a] if a == "--moonlight" => Some((Mode::Remote, greeter::Policy::load().hide_accounts)),
        [a] if a == "--preview" => Some((Mode::Preview, false)),
        [a, b] if a == "--preview" && b == "--private" => Some((Mode::Preview, true)),
        _ => None,
    }
}

fn tr(text: &str) -> String {
    thread_local! {
        static CATALOG: Option<gettext::Catalog> = {
            let code = std::env::var("UFLINUX_DISPLAY_LOCALE")
                .or_else(|_| std::env::var("LANG"))
                .unwrap_or_default();
            Language::from_code(&code).catalogs("uflinux-settings")
                .filter_map(|path| fs::File::open(path).ok())
                .find_map(|file| gettext::Catalog::parse(file).ok())
        };
    }
    CATALOG.with(|cat| {
        cat.as_ref()
            .map(|cat| cat.gettext(text))
            .unwrap_or(text)
            .to_owned()
    })
}

const LAST: &str = "/var/lib/uflinux-lockscreen/last-user";

fn accounts(passwd: &str, owner: Option<u32>) -> Vec<User> {
    settings_core::users::accounts(passwd, "", owner)
}

fn initial_account(
    mode: Mode,
    private: bool,
    users: &[User],
    last: impl FnOnce() -> Option<String>,
) -> Option<usize> {
    match mode {
        Mode::Lock => Some(0),
        Mode::Remote => None,
        _ if private => None,
        Mode::Preview => Some(0),
        Mode::Local => last()
            .and_then(|last| users.iter().position(|u| u.login == last.trim()))
            .or_else(|| (users.len() == 1).then_some(0)),
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Page {
    Login,
    Users,
    Network,
    Power,
}

struct Ui {
    mode: Mode,
    private: bool,
    users: Vec<User>,
    initial: Option<usize>,
    selected: Cell<Option<usize>>,
    page: Cell<Page>,
    busy: Cell<bool>,
    last_input: Cell<Instant>,
    main: glib::MainLoop,
    lock: gtk4_session_lock::Instance,
    client: RefCell<Option<greeter::Client>>,
    prompt: RefCell<Option<std::sync::mpsc::Sender<String>>>,
    panel: Column,
    stack: gtk::Stack,
    avatar: adw::Avatar,
    emblem: gtk::Image,
    name: gtk::Label,
    username: adw::EntryRow,
    password: adw::PasswordEntryRow,
    message: gtk::Label,
    submit: gtk::Button,
    switch: gtk::Button,
    header: Column,
    net: network::Panel,
}

fn label(text: &str, class: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .css_classes([class])
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .justify(gtk::Justification::Center)
        .build()
}

fn clear_secret(row: &adw::PasswordEntryRow) {
    row.set_text("");
    if let Some(text) = row.delegate().and_downcast::<gtk::Text>() {
        text.set_visibility(false);
    }
}

fn button(text: &str) -> gtk::Button {
    gtk::Button::with_label(&tr(text))
}

fn icon(name: &str, title: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(name);
    b.add_css_class("flat");
    b.set_tooltip_text(Some(&tr(title)));
    b.update_property(&[gtk::accessible::Property::Label(&tr(title))]);
    b
}

fn action(b: &gtk::Button, ui: &Rc<Ui>, f: impl Fn(&Rc<Ui>) + 'static) {
    let weak = Rc::downgrade(ui);
    b.connect_clicked(move |_| {
        if let Some(ui) = weak.upgrade() {
            f(&ui)
        }
    });
}

fn menu_row(
    ui: &Rc<Ui>,
    group: &adw::PreferencesGroup,
    title: &str,
    image: &impl IsA<gtk::Widget>,
    activate: impl Fn(&Rc<Ui>) + 'static,
) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_use_markup(false);
    row.set_title(title);
    row.set_title_lines(1);
    row.set_activatable(true);
    row.add_prefix(image);
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    let weak = Rc::downgrade(ui);
    row.connect_activated(move |_| {
        if let Some(ui) = weak.upgrade() {
            activate(&ui);
        }
    });
    group.add(&row);
    row
}

fn footer() -> Column {
    let row = Column::new(gtk::Orientation::Horizontal, 8);
    row.add_css_class("installer-footer");
    row
}

fn spacer() -> Column {
    let fill = Column::new(Vertical, 0);
    fill.set_hexpand(true);
    fill
}

fn subpage(ui: &Rc<Ui>, body: &impl IsA<gtk::Widget>, key: &str) {
    let page = Column::new(Vertical, 0);
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .min_content_height(156)
        .child(body)
        .build();
    page.append(&scroll);
    let bar = footer();
    let back = button("Back");
    action(&back, ui, |ui| ui.show(Page::Login));
    bar.append(&back);
    page.append(&bar);
    ui.stack.add_named(&page, Some(key));
}

impl Ui {
    fn new(mode: Mode, private: bool, main: glib::MainLoop) -> Rc<Self> {
        let users = if private {
            vec![]
        } else if mode == Mode::Preview {
            [("alex", "Alex Novak"), ("maya", "Maya Chen")]
                .into_iter()
                .map(|(login, name)| User {
                    login: login.into(),
                    name: name.into(),
                    ..User::default()
                })
                .collect()
        } else {
            let owner = (mode == Mode::Lock).then(|| unsafe { libc::getuid() });
            accounts(
                &fs::read_to_string("/etc/passwd").unwrap_or_default(),
                owner,
            )
        };
        let selected = initial_account(mode, private, &users, || fs::read_to_string(LAST).ok());
        let panel = Column::new(Vertical, 0);
        panel.set_css_classes(&["setup-panel", "signin"]);
        panel.set_overflow(gtk::Overflow::Hidden);
        let header = Column::new(gtk::Orientation::Horizontal, 8);
        header.add_css_class("setup-header");
        let logo = gtk::Image::from_icon_name("uflinux");
        logo.set_pixel_size(24);
        header.append(&logo);
        header.append(
            &gtk::Label::builder()
                .label("UFlinux")
                .css_classes(["heading"])
                .build(),
        );
        header.append(&spacer());
        let net = network::Panel::new();
        if mode == Mode::Lock {
            let status = gtk::Image::new();
            for property in ["icon-name", "tooltip-text"] {
                net.toggle
                    .bind_property(property, &status, property)
                    .sync_create()
                    .build();
            }
            header.append(&status);
        } else if mode != Mode::Remote {
            header.append(&net.toggle);
        }
        let power = icon("system-shutdown-symbolic", "Power");
        if matches!(mode, Mode::Local | Mode::Preview) {
            header.append(&power);
        }
        panel.append(&header);
        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::SlideLeftRight)
            .transition_duration(180)
            .vexpand(true)
            .build();
        panel.append(&stack);

        let page = Column::new(Vertical, 0);
        let body = Column::new(Vertical, 12);
        body.add_css_class("credentials");
        body.set_vexpand(true);
        body.set_valign(Align::Center);
        let avatar = adw::Avatar::new(86, None, true);
        let emblem = gtk::Image::from_icon_name("system-lock-screen-symbolic");
        emblem.set_pixel_size(40);
        emblem.add_css_class("accent");
        let name = label("", "title-1");
        name.set_lines(2);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let form = adw::PreferencesGroup::new();
        let username = adw::EntryRow::builder().title(tr("Username")).build();
        let password = adw::PasswordEntryRow::builder()
            .title(tr("Password"))
            .build();
        form.add(&username);
        form.add(&password);
        body.append(&avatar);
        body.append(&emblem);
        body.append(&name);
        body.append(&form);
        let message = label("", "error");
        message.set_visible(false);
        body.append(&message);
        page.append(&body);
        let bar = footer();
        let switch = button("Switch user");
        if mode == Mode::Lock {
            bar.append(&gtk::Image::from_icon_name("system-lock-screen-symbolic"));
            bar.append(
                &gtk::Label::builder()
                    .label(tr("Locked"))
                    .css_classes(["dim-label"])
                    .build(),
            );
        } else if !private {
            bar.append(&switch);
        }
        bar.append(&spacer());
        let submit = if mode == Mode::Lock {
            button("Unlock")
        } else {
            button("Sign in")
        };
        submit.add_css_class("suggested-action");
        bar.append(&submit);
        page.append(&bar);
        stack.add_named(&page, Some("login"));
        let ui = Rc::new(Self {
            mode,
            private,
            users,
            initial: selected,
            selected: Cell::new(selected),
            main,
            page: Cell::new(Page::Login),
            busy: Cell::new(false),
            last_input: Cell::new(Instant::now()),
            lock: gtk4_session_lock::Instance::new(),
            client: RefCell::default(),
            prompt: RefCell::default(),
            panel,
            stack,
            header,
            avatar,
            emblem,
            name,
            username,
            password,
            message,
            submit,
            switch,
            net,
        });
        if mode != Mode::Lock && !private {
            action(&ui.switch, &ui, |ui| ui.show(Page::Users));
        }
        if matches!(mode, Mode::Local | Mode::Preview) {
            action(&power, &ui, |ui| ui.show(Page::Power));
        }
        ui.setup_network();
        ui.setup_auth();
        ui.show(if selected.is_none() && !ui.users.is_empty() {
            Page::Users
        } else {
            Page::Login
        });
        ui
    }

    fn build_users(self: &Rc<Self>) {
        let list = Column::new(Vertical, 12);
        list.add_css_class("inner");
        list.append(&label(&tr("Switch user"), "title-2"));
        let accounts = adw::PreferencesGroup::new();
        for (index, user) in self.users.iter().enumerate() {
            let avatar = adw::Avatar::new(34, Some(&user.name), true);
            let row = menu_row(self, &accounts, &user.name, &avatar, move |ui| {
                ui.selected.set(Some(index));
                ui.show(Page::Login);
            });
            if user.name != user.login {
                row.set_subtitle_lines(1);
                row.set_subtitle(&user.login);
            }
        }
        let other = gtk::Image::from_icon_name("avatar-default-symbolic");
        other.set_size_request(34, -1);
        menu_row(self, &accounts, &tr("Other user"), &other, |ui| {
            ui.selected.set(None);
            ui.show(Page::Login);
        });
        list.append(&accounts);
        subpage(self, &list, "users");
    }

    fn build_power(self: &Rc<Self>) {
        let actions = Column::new(Vertical, 12);
        actions.add_css_class("inner");
        actions.append(&label(&tr("Power"), "title-2"));
        let choices = adw::PreferencesGroup::new();
        for (title, symbol, verb) in [
            settings_core::power::SESSION_RESTART,
            settings_core::power::SESSION_SHUTDOWN,
        ] {
            menu_row(
                self,
                &choices,
                &tr(title),
                &gtk::Image::from_icon_name(symbol),
                move |ui| {
                    if ui.mode == Mode::Preview {
                        ui.show(Page::Login);
                        return;
                    }
                    let ui = ui.clone();
                    glib::spawn_future_local(async move {
                        if settings_core::power::session_action(verb).await.is_err() {
                            ui.show(Page::Login);
                            ui.error(settings_core::mark("Power action unavailable"));
                        }
                    });
                },
            );
        }
        actions.append(&choices);
        subpage(self, &actions, "power");
    }

    fn show(self: &Rc<Self>, page: Page) {
        if self.busy.get() {
            return;
        }
        // Avoid constructing an avatar and row per account for a password-first login.
        match page {
            Page::Users if self.stack.child_by_name("users").is_none() => self.build_users(),
            Page::Power if self.stack.child_by_name("power").is_none() => self.build_power(),
            _ => {}
        }
        self.last_input.set(Instant::now());
        self.page.set(page);
        self.message.set_visible(false);
        clear_secret(&self.password);
        self.username.set_text("");
        self.net.leave();
        let selected = self.selected.get().and_then(|i| self.users.get(i));
        let manual = selected.is_none() && self.mode != Mode::Lock;
        self.username.set_visible(manual);
        self.avatar.set_visible(selected.is_some());
        self.emblem.set_visible(selected.is_none());
        let name = selected
            .map(|u| u.name.clone())
            .unwrap_or_else(|| if manual { tr("Welcome") } else { tr("Locked") });
        self.avatar.set_text(Some(&name));
        self.name.set_text(&name);
        self.stack.set_visible_child_name(match page {
            Page::Login => "login",
            Page::Users => "users",
            Page::Network => "network",
            Page::Power => "power",
        });
        if page == Page::Login {
            self.focus();
        }
    }

    fn focus(&self) {
        if self.username.is_visible() && self.username.text().is_empty() {
            self.username.grab_focus();
        } else {
            self.password.grab_focus();
        }
    }

    fn error(&self, text: &str) {
        self.message.set_text(&tr(text));
        self.message.set_visible(true);
    }
}

fn software_only() -> bool {
    if std::path::Path::new("/dev/nvidia0").exists() {
        return false;
    }
    match fs::read_dir("/dev/dri") {
        Ok(mut devices) => devices.all(|entry| {
            entry.is_ok_and(|device| {
                !device
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(b"renderD")
            })
        }),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

fn main() -> std::process::ExitCode {
    let Some((mode, private)) = options(&std::env::args().skip(1).collect::<Vec<_>>()) else {
        eprintln!(
            "Usage: uflinux-lockscreen --greeter | --moonlight | --lock | --preview [--private]"
        );
        return std::process::ExitCode::FAILURE;
    };
    if mode == Mode::Lock && std::env::var_os("UFLINUX_RDS_MODE").is_some() {
        return std::process::ExitCode::FAILURE;
    }
    // Set up the pre-login locale before GTK or any worker threads start.
    if matches!(mode, Mode::Local | Mode::Remote)
        && let Ok(lang) = fs::read_to_string("/etc/uflinux-locale")
    {
        let region = fs::read_to_string("/etc/uflinux-region").unwrap_or_default();
        let regional = match region.trim() {
            "" | "auto" => lang.trim(),
            other => other,
        };
        unsafe {
            std::env::set_var("LANG", lang.trim());
            std::env::set_var("UFLINUX_REGIONAL_LOCALE", regional);
        }
    }
    // Keep an explicit renderer and GTK's hardware path. Software-only greeters
    // can avoid initializing Mesa's shader compiler just to paint the login form.
    if matches!(mode, Mode::Local | Mode::Remote)
        && std::env::var_os("GSK_RENDERER").is_none()
        && software_only()
    {
        // Still single-threaded, as for the locale setup above.
        unsafe { std::env::set_var("GSK_RENDERER", "cairo") };
    }
    let background = (mode != Mode::Lock).then(|| gio::spawn_blocking(screen::sign_in_picture));
    if adw::init().is_err() {
        return std::process::ExitCode::FAILURE;
    }
    adw::StyleManager::default().set_color_scheme(adw::ColorScheme::PreferDark);
    let css = gtk::CssProvider::new();
    css.load_from_string(concat!(
        include_str!("../../shared/setup.css"),
        include_str!("style.css")
    ));
    gtk::style_context_add_provider_for_display(
        &gtk::gdk::Display::default().unwrap(),
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let main = glib::MainLoop::new(None, false);
    let load_style = move || {
        use settings_core::theme;
        let (choice, dark) = if mode == Mode::Lock {
            let settings = theme::settings();
            let mut choice = theme::Preferences::load().choice;
            if choice.stock() {
                choice.accent = theme::accent(settings.as_ref()).unwrap_or(choice.accent)
            }
            (choice, theme::effective(settings.as_ref()) != theme::LIGHT)
        } else {
            let login = theme::Login::load();
            (login.choice, !login.light)
        };
        adw::StyleManager::default().set_color_scheme(if dark {
            adw::ColorScheme::ForceDark
        } else {
            adw::ColorScheme::ForceLight
        });
        live_theme::apply(
            &choice,
            dark,
            theme::accelerated()
                && std::env::var("UFLINUX_BACKGROUND_EFFECT").as_deref() == Ok("1"),
            true,
            adw::StyleManager::default().is_high_contrast(),
        );
    };
    let ui = Ui::new(mode, private, main.clone());
    if let Some(background) = background {
        load_style();
        ui.sign_in(background);
    } else if !ui.lock_session() {
        return std::process::ExitCode::FAILURE;
    }
    if mode == Mode::Lock {
        glib::idle_add_local_once(load_style);
    }
    main.run();
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accounts_are_interactive_or_bound_to_owner() {
        let fixture = "root:x:0:0::/:/bin/sh\nalex:x:1000:10:Alex Novak,,,:/home/alex:/bin/ash\nservice:x:1001:10::/:/sbin/nologin";
        let normal = accounts(fixture, None);
        assert_eq!(normal.len(), 1);
        assert_eq!(normal[0].name, "Alex Novak");
        assert_eq!(accounts(fixture, Some(1001))[0].login, "service");
    }
    #[test]
    fn only_local_standard_login_reads_the_last_account() {
        let users = accounts(
            "bob:x:1000:10:Bob:/:/bin/sh\nalex:x:1001:10:Alex:/:/bin/sh",
            None,
        );
        assert_eq!(
            initial_account(Mode::Local, false, &users, || Some("bob".into())),
            Some(1)
        );
        assert_eq!(
            initial_account(Mode::Local, false, &users, || Some("deleted".into())),
            None
        );
        assert_eq!(
            initial_account(Mode::Local, false, &users[..1], || None),
            Some(0)
        );
        for (mode, private) in [
            (Mode::Remote, false),
            (Mode::Remote, true),
            (Mode::Local, true),
        ] {
            assert!(initial_account(mode, private, &users, || panic!()).is_none());
        }
    }

    #[test]
    #[ignore = "requires a private GTK display"]
    fn sign_in_focus_and_menus() {
        adw::init().unwrap();
        for private in [false, true] {
            let main = glib::MainLoop::new(None, false);
            let ui = Ui::new(Mode::Preview, private, main.clone());
            assert!(ui.stack.child_by_name("users").is_none());
            assert!(ui.stack.child_by_name("power").is_none());
            ui.sign_in(gio::spawn_blocking(screen::sign_in_picture));
            let timer = main.clone();
            glib::timeout_add_local_once(Duration::from_millis(500), move || timer.quit());
            main.run();
            let root = ui.panel.root().unwrap();
            let focus = root.focus().unwrap();
            if private {
                assert!(focus.is_ancestor(&ui.username));
                assert!(ui.switch.parent().is_none());
            } else {
                assert!(focus.is_ancestor(&ui.password));
                ui.switch.emit_clicked();
                let users = ui.stack.child_by_name("users").unwrap();
                assert_eq!(ui.stack.visible_child(), Some(users.clone()));
                ui.cancel();
                ui.switch.emit_clicked();
                assert_eq!(ui.stack.visible_child(), Some(users));
                ui.cancel();
            }
            ui.show(Page::Power);
            assert_eq!(ui.stack.visible_child_name().as_deref(), Some("power"));
            ui.cancel();
            ui.net.toggle.emit_clicked();
            assert_eq!(ui.stack.visible_child_name().as_deref(), Some("network"));
            ui.cancel();
            assert_eq!(ui.stack.visible_child_name().as_deref(), Some("login"));
            root.downcast::<gtk::Window>().unwrap().destroy();
        }
    }

    #[test]
    fn preview_cannot_modify_a_real_mode() {
        for mode in ["--lock", "--greeter", "--moonlight"] {
            assert!(options(&[mode.into(), "--private".into()]).is_none());
            assert!(options(&[mode.into(), "--preview".into()]).is_none());
        }
    }
}
