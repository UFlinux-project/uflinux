use super::*;
use settings_core::users::{self as accounts, Change, User};
use std::{cell::RefCell, os::unix::net::UnixDatagram, rc::Weak};
use zeroize::Zeroizing;

#[path = "login_background.rs"]
mod login_background;

fn me() -> u32 {
    unsafe { libc::getuid() }
}

pub fn page(app: &Rc<App>, parent: &gtk::Box) {
    let tabs = adw::ViewStack::builder()
        .vhomogeneous(false)
        .enable_transitions(true)
        .transition_duration(150)
        .build();
    tabs.set_widget_name("page-tabs");
    let modes = flyout::inline_switcher(&tabs);
    modes.set_halign(gtk::Align::Center);
    let mine = gtk::Box::new(gtk::Orientation::Vertical, 24);
    let manage = gtk::Box::new(gtk::Orientation::Vertical, 24);
    for (name, body, icon) in [
        (mark("My Account"), &mine, "avatar-default-symbolic"),
        (mark("Manage"), &manage, "system-users-symbolic"),
    ] {
        body.set_widget_name(name);
        // Leave room inside the stack for the last card’s shadow.
        body.set_margin_bottom(6);
        tabs.add_titled_with_icon(body, Some(name), &tr(name), icon);
    }
    parent.append(&modes);
    parent.append(&tabs);

    manage.append(&people());
    let others = group(&manage, "Other users");
    let add = gtk::Button::builder()
        .child(
            &adw::ButtonContent::builder()
                .icon_name("list-add-symbolic")
                .label(tr("Add User"))
                .build(),
        )
        .valign(gtk::Align::Center)
        .css_classes(["pill"])
        .build();
    others.set_header_suffix(Some(&add));
    let login = group(&manage, "Sign-in screen");
    login.set_description(Some(&tr("Applies to local and Moonlight sign-in for everyone. Unlocking still shows the current user.")));
    toggle_with_icon(
        app,
        Surface::Full,
        &login,
        mark("Hide user accounts on the sign-in screen"),
        "view-conceal-symbolic",
        false,
        |s| s.hide_accounts,
        |hide| Action::System {
            operation: SystemAction::SetLoginPrivacy { hide },
        },
    );

    let page = Rc::new(List {
        app: Rc::downgrade(app),
        mine: mine.downgrade(),
        others: others.downgrade(),
        rows: RefCell::new(Vec::new()),
        current: RefCell::new(None),
    });
    login_background::row(&page, &login);
    super::themes::login_row(app, &login);
    page.refresh();
    let target = page.clone();
    add.connect_clicked(move |_| target.editor(None));
    let target = page.clone();
    parent.connect_map(move |_| target.refresh());
    // Listen only for account database changes, never poll from the desktop shell.
    for path in ["/etc/passwd", "/etc/group"] {
        if let Ok(monitor) = gio::File::for_path(path)
            .monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
        {
            let target = page.clone();
            monitor.connect_changed(move |_, _, _, _| target.refresh());
            parent.connect_destroy(move |_| {
                monitor.cancel();
            });
        }
    }
}

struct List {
    app: Weak<App>,
    mine: glib::WeakRef<gtk::Box>,
    others: glib::WeakRef<adw::PreferencesGroup>,
    rows: RefCell<Vec<adw::ActionRow>>,
    current: RefCell<Option<User>>,
}

fn role_name(user: &User) -> glib::GString {
    if user.admin {
        tr("Administrator")
    } else {
        tr("Standard")
    }
}

fn people() -> gtk::Overlay {
    let group = gtk::Overlay::builder()
        .halign(gtk::Align::Center)
        .accessible_role(gtk::AccessibleRole::Presentation)
        .build();
    let sides = gtk::Box::new(gtk::Orientation::Horizontal, 36);
    sides.set_margin_top(18);
    for class in ["left", "right"] {
        let person = icon("avatar-default-symbolic", 30);
        person.set_css_classes(&["profile-person", class]);
        sides.append(&person);
    }
    group.set_child(Some(&sides));
    let center = icon("avatar-default-symbolic", 40);
    center.set_halign(gtk::Align::Center);
    center.set_valign(gtk::Align::Start);
    center.add_css_class("profile-person");
    group.add_overlay(&center);
    group
}

// Keep the illustration centered on the avatar, even in the collapsed layout.
fn portrait(name: &str) -> gtk::Overlay {
    let art = gtk::DrawingArea::builder()
        .content_height(166)
        .can_target(false)
        .build();
    art.add_css_class("accent");
    art.set_draw_func(|area, cr, width, height| {
        let color = area.color();
        let tint = |alpha| {
            cr.set_source_rgba(
                color.red().into(),
                color.green().into(),
                color.blue().into(),
                alpha,
            )
        };
        cr.translate(width as f64 / 2., height as f64 / 2.);
        let dot = |x, y, radius, alpha| {
            tint(alpha);
            cr.arc(x, y, radius, 0., std::f64::consts::TAU);
            let _ = cr.fill();
        };
        dot(0., 0., 79., 0.06);
        dot(0., 0., 66., 0.10);
        for (x, y, r) in [
            (-116., 12., 4.),
            (-75., 47., 3.),
            (84., -34., 5.),
            (128., 6., 2.5),
        ] {
            dot(x, y, r, 0.45);
        }
        for (x, y, r) in [(-91., -22., 11.), (94., 30., 8.)] {
            tint(0.7);
            cr.move_to(x - r, y);
            cr.curve_to(x, y - 1., x - 1., y, x, y - r);
            cr.curve_to(x + 1., y, x, y - 1., x + r, y);
            cr.curve_to(x, y + 1., x + 1., y, x, y + r);
            cr.curve_to(x - 1., y, x, y + 1., x - r, y);
            let _ = cr.fill();
        }
    });
    let portrait = gtk::Overlay::new();
    portrait.set_child(Some(&art));
    let avatar = adw::Avatar::new(112, Some(name), true);
    avatar.set_halign(gtk::Align::Center);
    avatar.set_valign(gtk::Align::Center);
    portrait.add_overlay(&avatar);
    portrait
}

impl List {
    fn refresh(self: &Rc<Self>) {
        let (Some(mine), Some(others)) = (self.mine.upgrade(), self.others.upgrade()) else {
            return;
        };
        let users = match accounts::local() {
            Ok(users) => users,
            Err(e) => {
                if let Some(app) = self.app.upgrade() {
                    app.error(&e);
                }
                return;
            }
        };
        let current = users.iter().find(|user| user.uid == me());
        if mine.first_child().is_none() || current != self.current.borrow().as_ref() {
            clear(&mine);
            if let Some(user) = current {
                self.profile(&mine, user);
            } else {
                mine.append(
                    &adw::StatusPage::builder()
                        .icon_name("avatar-default-symbolic")
                        .title(tr("No local profile"))
                        .description(tr("This session is not using a local user account."))
                        .build(),
                );
            }
            self.current.replace(current.cloned());
        }
        let mut rows = self.rows.borrow_mut();
        for row in rows.drain(..) {
            others.remove(&row);
        }
        for user in users.into_iter().filter(|user| user.uid != me()) {
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .activatable(true)
                .title(&user.name)
                .subtitle(format!("{}  ·  {}", user.login, role_name(&user)))
                .title_lines(1)
                .subtitle_lines(1)
                .build();
            row.add_prefix(&adw::Avatar::new(40, Some(&user.name), true));
            row.add_suffix(&icon("go-next-symbolic", 16));
            let weak = Rc::downgrade(self);
            row.connect_activated(move |_| {
                if let Some(page) = weak.upgrade() {
                    page.editor(Some(user.clone()));
                }
            });
            others.add(&row);
            rows.push(row);
        }
        let empty = tr("Add a user to give someone their own desktop and files.");
        others.set_description(rows.is_empty().then_some(&empty));
    }

    fn profile(self: &Rc<Self>, mine: &gtk::Box, user: &User) {
        let header = gtk::Box::new(gtk::Orientation::Vertical, 6);
        header.append(&portrait(&user.name));
        let name = gtk::Label::builder()
            .label(&user.name)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["title-1"])
            .build();
        header.append(&name);
        let details = gtk::Label::builder()
            .label(format!("{}  ·  {}", user.login, role_name(user)))
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["dim-label"])
            .build();
        header.append(&details);
        mine.append(&header);
        let actions = group(mine, NO_TEXT);
        let edit = info(
            mark("Edit Profile"),
            mark("Full name and account type"),
            "document-edit-symbolic",
        );
        edit.set_activatable(true);
        edit.add_suffix(&icon("go-next-symbolic", 16));
        let page = self.clone();
        let account = user.clone();
        edit.connect_activated(move |_| page.editor(Some(account.clone())));
        actions.add(&edit);

        let change = info(mark("Change Password"), NO_TEXT, "dialog-password-symbolic");
        change.set_activatable(true);
        change.add_suffix(&icon("go-next-symbolic", 16));
        let page = self.clone();
        let account = user.clone();
        change.connect_activated(move |row| page.password(row, account.clone()));
        actions.add(&change);
    }

    fn editor(self: &Rc<Self>, user: Option<User>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let creating = user.is_none();
        let own = user.as_ref().is_some_and(|u| u.uid == me());
        let initial = user.clone().unwrap_or_default();
        let form = Form::new(
            self,
            if creating {
                mark("Add User")
            } else if own {
                mark("Edit Profile")
            } else {
                mark("Manage User")
            },
            if creating {
                mark("Create User")
            } else {
                mark("Save")
            },
        );
        let avatar = adw::Avatar::new(72, Some(&initial.name), true);
        avatar.set_halign(gtk::Align::Center);
        form.body.append(&avatar);
        let info = group(&form.body, NO_TEXT);
        let name = entry(&info, "Full name", &initial.name);
        name.set_width_chars(28);
        name.connect_changed(move |field| avatar.set_text(Some(&field.text())));
        if !creating {
            let login = adw::ActionRow::builder()
                .title(tr("Username"))
                .subtitle(&initial.login)
                .subtitle_selectable(true)
                .use_markup(false)
                .build();
            login.add_suffix(&icon("changes-prevent-symbolic", 16));
            info.add(&login);
        }
        let permissions = group(&form.body, NO_TEXT);
        let choices = gtk::StringList::new(&[&tr("Standard"), &tr("Administrator")]);
        let role = adw::ComboRow::builder()
            .title(tr("Account type"))
            .model(&choices)
            .selected(initial.admin as u32)
            .build();
        role.set_sensitive(!(own && initial.admin));
        permissions.add(&role);
        let describe = |group: &adw::PreferencesGroup, admin: bool| {
            let text = if admin {
                tr("Administrators can install software, manage users and change system settings.")
            } else {
                tr("Standard users can use apps and manage their own files and preferences.")
            };
            group.set_description(Some(&text));
        };
        describe(&permissions, initial.admin);
        let weak = permissions.downgrade();
        role.connect_selected_notify(move |row| {
            if let Some(group) = weak.upgrade() {
                describe(&group, row.selected() == 1);
            }
        });
        if let Some(user) = user.clone().filter(|_| !own) {
            let actions = group(&form.body, NO_TEXT);
            let change = adw::ActionRow::builder()
                .title(tr("Reset Password"))
                .activatable(true)
                .build();
            change.add_prefix(&icon("dialog-password-symbolic", 18));
            change.add_suffix(&icon("go-next-symbolic", 16));
            let page = self.clone();
            let target = user.clone();
            change.connect_activated(move |row| page.password(row, target.clone()));
            actions.add(&change);
            let remove = gtk::Button::with_label(&tr("Remove User…"));
            remove.set_css_classes(&["flat", "destructive-action"]);
            remove.set_halign(gtk::Align::Center);
            let page = self.clone();
            let parent = form.dialog.downgrade();
            remove.connect_clicked(move |_| {
                if let Some(d) = parent.upgrade() {
                    page.remove(&d, user.clone());
                }
            });
            form.body.append(&remove);
        }
        let first = name.clone();
        if let Some(user) = user {
            form.save.set_sensitive(false);
            let save = form.save.downgrade();
            let original = user.clone();
            let changed = move |name: &Field, role: &adw::ComboRow| {
                if let Some(save) = save.upgrade() {
                    save.set_sensitive(
                        name.text().trim() != original.name
                            || role.selected() != original.admin as u32,
                    );
                }
            };
            let watch = changed.clone();
            let target = role.downgrade();
            name.connect_changed(move |field| {
                if let Some(role) = target.upgrade() {
                    watch(field, &role);
                }
            });
            let target = name.downgrade();
            role.connect_selected_notify(move |row| {
                if let Some(name) = target.upgrade() {
                    changed(&name, row);
                }
            });
            form.submit(
                move || {
                    let name = display_name(&name)?;
                    let admin = role.selected() == 1;
                    Ok((
                        Change::Edit {
                            user: user.clone(),
                            name,
                            admin,
                        },
                        empty(),
                    ))
                },
                None,
            );
        } else {
            let login = entry(&info, "Username", "");
            let username = login.clone();
            let previous = RefCell::new(String::new());
            name.connect_changed(move |field| {
                if username.text().is_empty()
                    || username.text().as_str() == previous.borrow().as_str()
                {
                    let suggestion = accounts::suggested_user(&field.text());
                    username.set_text(&suggestion);
                    previous.replace(suggestion);
                }
            });
            let passwords = Passwords::new(&form.body, false);
            form.submit(move || {
                let login = login.text().to_string();
                let name = display_name(&name)?;
                let admin = role.selected() == 1;
                if !accounts::valid_login(&login) {
                    return Err(mark(
                        "Use up to 31 lowercase letters, numbers, underscores or hyphens. Start with a letter or underscore."
                    ));
                }
                if accounts::local().is_ok_and(|list| list.iter().any(|u| u.login == login)) {
                    return Err(mark("That username is already taken."));
                }
                Ok((Change::Create { login, name, admin }, passwords.take()?))
            }, None);
        }
        form.dialog.present(app.parent().as_ref());
        if creating || own {
            first.grab_focus();
        }
    }

    fn password(self: &Rc<Self>, parent: &impl IsA<gtk::Widget>, user: User) {
        let own = user.uid == me();
        let title = if own {
            mark("Change Password")
        } else {
            mark("Reset Password")
        };
        let form = Form::new(self, title, title);
        form.body.append(&identity(&user));
        let passwords = Passwords::new(&form.body, own);
        let focus = passwords.current.as_ref().unwrap_or(&passwords.new).clone();
        form.submit(
            move || Ok((Change::Password { user: user.clone() }, passwords.take()?)),
            None,
        );
        let retry = focus.downgrade();
        form.error.connect_visible_notify(move |label| {
            if label.is_visible()
                && let Some(field) = retry.upgrade()
            {
                field.grab_focus();
            }
        });
        form.dialog.present(Some(parent));
        focus.grab_focus();
    }

    fn remove(self: &Rc<Self>, parent: &adw::Dialog, user: User) {
        let form = Form::new(self, mark("Remove User"), mark("Remove User"));
        form.body.append(&identity(&user));
        let files = group(&form.body, NO_TEXT);
        let delete = adw::SwitchRow::builder()
            .title(tr("Delete home folder"))
            .subtitle(tr(
                "Leave off to keep files in /home/.uflinux-removed/ for an administrator to recover."
            ))
            .build();
        files.add(&delete);
        form.save.set_css_classes(&["destructive-action"]);
        form.dialog.set_default_widget(gtk::Widget::NONE);
        form.submit(
            move || {
                Ok((
                    Change::Remove {
                        user: user.clone(),
                        delete_files: delete.is_active(),
                    },
                    empty(),
                ))
            },
            Some(parent.downgrade()),
        );
        form.dialog.present(Some(parent));
    }
}

fn display_name(field: &Field) -> std::result::Result<String, &'static str> {
    let name = field.text().trim().to_owned();
    if accounts::valid_name(&name) {
        Ok(name)
    } else {
        Err(mark(
            "Enter a name of up to 128 characters without commas or colons.",
        ))
    }
}

fn identity(user: &User) -> gtk::Box {
    let header = gtk::Box::new(gtk::Orientation::Vertical, 6);
    header.append(&adw::Avatar::new(60, Some(&user.name), true));
    let name = gtk::Label::new(Some(&user.name));
    name.add_css_class("title-3");
    name.set_ellipsize(gtk::pango::EllipsizeMode::End);
    header.append(&name);
    let login = gtk::Label::new(Some(&user.login));
    login.add_css_class("dim-label");
    header.append(&login);
    header
}

type Packet = Zeroizing<Vec<u8>>;
fn empty() -> Packet {
    Zeroizing::new(vec![0])
}

struct Passwords {
    current: Option<Secret>,
    new: Secret,
    repeat: Secret,
}
impl Passwords {
    fn new(parent: &gtk::Box, own: bool) -> Self {
        let group = group(parent, NO_TEXT);
        group.set_description(Some(&tr(
            "Use at least eight characters for your password.",
        )));
        let current = own.then(|| secret(&group, "Current password", ""));
        let new = secret(&group, "New password", "");
        let repeat = secret(&group, "Repeat password", "");
        Self {
            current,
            new,
            repeat,
        }
    }

    fn take(&self) -> std::result::Result<Packet, &'static str> {
        if self.current.as_ref().is_some_and(|p| p.text().is_empty()) {
            return Err(mark("Enter your current password."));
        }
        if !accounts::valid_password(&self.new.text()) {
            return Err(mark(
                "Use 8 to 1024 characters without colons or line breaks.",
            ));
        }
        if self.new.text() != self.repeat.text() {
            return Err(mark("Passwords do not match."));
        }
        let mut bytes = Zeroizing::new(Vec::with_capacity(8193));
        if let Some(field) = &self.current {
            if field.text().len() > 4096 {
                return Err(mark("The current password is too long."));
            }
            bytes.extend_from_slice(field.text().as_bytes());
        }
        bytes.push(0);
        bytes.extend_from_slice(self.new.text().as_bytes());
        self.clear();
        Ok(bytes)
    }
    fn clear(&self) {
        for field in self.current.iter().chain([&self.new, &self.repeat]) {
            field.set_text("");
        }
    }
}
impl Drop for Passwords {
    fn drop(&mut self) {
        self.clear();
    }
}

struct Form {
    page: Rc<List>,
    dialog: adw::Dialog,
    body: gtk::Box,
    save: gtk::Button,
    error: gtk::Label,
}
impl Form {
    fn new(page: &Rc<List>, title: &str, action: &str) -> Self {
        let body = gtk::Box::new(gtk::Orientation::Vertical, 16);
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_top(10);
        body.set_margin_bottom(16);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .child(&body)
            .build();
        let view = adw::ToolbarView::new();
        let header = adw::HeaderBar::builder()
            .show_end_title_buttons(false)
            .show_start_title_buttons(false)
            .build();
        let cancel = gtk::Button::with_label(&tr("Cancel"));
        let save = gtk::Button::with_label(&tr(action));
        save.add_css_class("suggested-action");
        header.pack_start(&cancel);
        header.pack_end(&save);
        view.add_top_bar(&header);
        view.set_content(Some(&scroll));
        let error = gtk::Label::builder()
            .wrap(true)
            .max_width_chars(44)
            .margin_top(10)
            .visible(false)
            .margin_bottom(12)
            .margin_start(16)
            .margin_end(16)
            .build();
        error.add_css_class("error");
        view.add_bottom_bar(&error);
        let dialog = adw::Dialog::builder()
            .title(tr(title))
            .content_width(450)
            .follows_content_size(true)
            .child(&view)
            .build();
        dialog.set_default_widget(Some(&save));
        let weak = dialog.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(d) = weak.upgrade() {
                d.close();
            }
        });
        Self {
            page: page.clone(),
            dialog,
            body,
            save,
            error,
        }
    }
    fn submit(
        &self,
        get: impl Fn() -> std::result::Result<(Change, Packet), &'static str> + 'static,
        parent: Option<glib::WeakRef<adw::Dialog>>,
    ) {
        let page = self.page.clone();
        let weak = self.dialog.downgrade();
        let error = self.error.clone();
        self.save.connect_clicked(move |_| {
            let Some(dialog) = weak.upgrade() else { return };
            let (action, packet) = match get() {
                Ok(pair) => pair,
                Err(message) => {
                    error.set_text(&tr(message));
                    error.set_visible(true);
                    return;
                }
            };
            let page = page.clone();
            let parent = parent.clone();
            let error = error.clone();
            error.set_visible(false);
            glib::spawn_future_local(async move {
                if let Change::Remove {
                    user,
                    delete_files: true,
                } = &action
                    && !confirm_delete(&dialog, user).await
                {
                    return;
                }
                dialog.set_can_close(false);
                dialog.set_sensitive(false);
                let result = send(&action, packet).await;
                dialog.set_sensitive(true);
                dialog.set_can_close(true);
                page.refresh();
                match result {
                    Ok(path) => {
                        dialog.close();
                        if let Some(parent) = parent.and_then(|p| p.upgrade()) {
                            parent.close();
                        }
                        if let Some(app) = page.app.upgrade() {
                            saved(&app, action, &path);
                        }
                    }
                    Err(e) => {
                        error.set_text(&tr(bus::error_message(&e)));
                        error.set_visible(true);
                    }
                }
            });
        });
    }
}

async fn confirm_delete(dialog: &adw::Dialog, user: &User) -> bool {
    let body =
        tr("Removing {user} will also permanently delete their home folder and everything in it.")
            .replace("{user}", &user.login);
    let confirm = adw::AlertDialog::builder()
        .heading(tr("Permanently delete these files?"))
        .body(body)
        .build();
    confirm.add_response("cancel", &tr("Cancel"));
    confirm.add_response("delete", &tr("Delete Files"));
    confirm.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    confirm.set_close_response("cancel");
    confirm.set_default_response(Some("cancel"));
    confirm.choose_future(Some(dialog)).await == "delete"
}

fn saved(app: &App, action: Change, path: &str) {
    app.error("");
    if !path.is_empty() {
        let body =
            tr("An administrator can recover the files from {path}.").replace("{path}", path);
        let info = adw::AlertDialog::builder()
            .heading(tr("User removed"))
            .body(body)
            .build();
        info.add_response("ok", &tr("Done"));
        info.present(app.parent().as_ref());
        return;
    }
    app.toast(match action {
        Change::Create { .. } => mark("User created."),
        Change::Edit { user, admin, .. } if admin != user.admin => {
            mark("Account updated. The new role takes effect at the next sign-in.")
        }
        Change::Edit { .. } => mark("Account updated."),
        Change::Password { .. } => mark("Password changed."),
        Change::Remove { .. } => mark("User removed."),
    });
}

async fn ensure_agent() -> Result<()> {
    let failed = mark("Could not contact the account service.");
    let session = gio::bus_get_future(gio::BusType::Session)
        .await
        .map_err(|_| failed)?;
    bus::call(
        &session,
        "org.uflinux.Desktop",
        "/org/uflinux/Desktop/Authorization",
        "org.uflinux.Desktop.Authorization1",
        "EnsureAuthorizationAgent",
        None,
    )
    .await?;
    Ok(())
}

/// Pass only a descriptor in D-Bus. The peer reads one bounded message after authorization.
async fn send(change: &Change, packet: Packet) -> Result<String> {
    let failed = mark("Could not contact the account service.");
    let (writer, reader) = UnixDatagram::pair().map_err(|_| failed)?;
    writer.send(&packet).map_err(|_| failed)?;
    drop(packet);
    drop(writer);
    let list = gio::UnixFDList::new();
    let handle = glib::variant::Handle(list.append(reader).map_err(|_| failed)?);
    let json = serde_json::to_string(change).map_err(|_| failed)?;
    if !matches!(change, Change::Password { user } if user.uid == me()) {
        ensure_agent().await?;
    }
    let system = gio::bus_get_future(gio::BusType::System)
        .await
        .map_err(|_| failed)?;
    let (reply, _) = system
        .call_with_unix_fd_list_future(
            Some(SYSTEM_NAME),
            SYSTEM_PATH,
            SYSTEM_NAME,
            "ManageUser",
            Some(&(json, handle).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            120_000,
            Some(&list),
        )
        .await
        .map_err(|e| e.message().to_string())?;
    reply
        .get::<(String,)>()
        .map(|r| r.0)
        .ok_or_else(|| failed.into())
}
