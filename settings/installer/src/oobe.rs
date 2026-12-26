use super::*;

#[derive(Default)]
pub(super) struct Setup {
    pub lock: Option<std::fs::File>,
    pub keyboard: bool,
    pub personalize: bool,
    pub done: bool,
    pub network: Option<Rc<app::App>>,
    pub network_view: Option<gtk::Box>,
    pub network_notice: Option<gtk::Box>,
    pub dots: gtk::Box,
    pub power: gtk::MenuButton,
    pub stack: gtk::Stack,
    pub last_page: Option<usize>,
}

pub(super) fn shell(window: &adw::ApplicationWindow, content: &gtk::Box, setup: &Setup) {
    let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let top = gtk::CenterBox::new();
    top.add_css_class("setup-header");
    let brand = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let logo = gtk::Image::from_icon_name("uflinux");
    logo.set_pixel_size(24);
    brand.append(&logo);
    brand.append(
        &gtk::Label::builder()
            .label("UFlinux")
            .css_classes(["heading"])
            .build(),
    );
    top.set_start_widget(Some(&brand));
    setup.dots.set_spacing(6);
    setup.dots.set_valign(gtk::Align::Center);
    top.set_center_widget(Some(&setup.dots));
    setup.power.set_icon_name("system-shutdown-symbolic");
    setup.power.add_css_class("flat");
    top.set_end_widget(Some(&setup.power));
    panel.append(&top);
    panel.append(content);
    frame(window, &panel, 740);
}

pub(super) fn frame(window: &adw::ApplicationWindow, panel: &impl IsA<gtk::Widget>, width: i32) {
    window.set_decorated(false);
    window.fullscreen();
    let background = gtk::Box::new(gtk::Orientation::Vertical, 0);
    background.add_css_class("setup-background");
    panel.add_css_class("setup-panel");
    panel.set_overflow(gtk::Overflow::Hidden);
    let horizontal = adw::Clamp::builder()
        .maximum_size(width)
        .tightening_threshold(640)
        .child(panel)
        .build();
    let vertical = adw::Clamp::builder()
        .orientation(gtk::Orientation::Vertical)
        .maximum_size(690)
        .tightening_threshold(540)
        .vexpand(true)
        .margin_top(14)
        .margin_bottom(14)
        .margin_start(14)
        .margin_end(14)
        .child(&horizontal)
        .build();
    background.append(&vertical);
    window.set_content(Some(&background));
}

pub(super) fn navigation(state: &Installer) {
    let w = &state.wizard;
    let s = &state.setup;
    let tr = |key| translate(key, w.language);
    state.window.set_title(Some(&tr(mark("UFlinux Setup"))));
    state.footer.set_visible(w.step != 7 || s.done);
    state.back.set_visible(w.step > 0 && w.step < 7);
    state.back.set_label(&tr("Back"));
    forward(state);
    let current = index(state);
    if s.dots.first_child().is_none() {
        for _ in 0..10 {
            let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            dot.add_css_class("setup-dot");
            s.dots.append(&dot);
        }
    }
    let mut next = s.dots.first_child();
    let mut i = 0;
    while let Some(dot) = next {
        for (class, active) in [("filled", i <= current), ("current", i == current)] {
            if active {
                dot.add_css_class(class);
            } else {
                dot.remove_css_class(class);
            }
        }
        next = dot.next_sibling();
        i += 1;
    }
    s.dots
        .update_property(&[gtk::accessible::Property::Label(&format!(
            "{} / 10",
            current + 1
        ))]);
    session::power(state);
}

fn index(state: &Installer) -> usize {
    if state.on_network() {
        return 4;
    }
    match state.wizard.step {
        0 => 0,
        1 if !state.setup.keyboard => 1,
        4 if state.setup.personalize => 6,
        step if step >= 5 => step + 2,
        step => step + 1,
    }
}

// GTK may finish immediately with reduced motion, or interrupt a slide on Back.
pub(super) fn prune_pages(stack: &gtk::Stack) {
    if stack.is_transition_running() {
        return;
    }
    let Some(visible) = stack.visible_child() else {
        return;
    };
    let mut next = stack.first_child();
    while let Some(child) = next {
        next = child.next_sibling();
        if child != visible {
            stack.remove(&child);
        }
    }
}

pub(super) fn page(state: &mut Installer) {
    let current = index(state);
    let s = &mut state.setup;
    if s.last_page == Some(current) {
        return;
    }
    state.page = gtk::Box::new(gtk::Orientation::Vertical, 16);
    state.page.add_css_class("installer-page");
    state.page.set_valign(gtk::Align::Center);
    s.stack.add_child(&state.page);
    s.stack
        .set_transition_type(if s.last_page.is_some_and(|last| last > current) {
            gtk::StackTransitionType::SlideRight
        } else {
            gtk::StackTransitionType::SlideLeft
        });
    s.stack.set_visible_child(&state.page);
    prune_pages(&s.stack);
    s.last_page = Some(current);
}

pub(super) fn heading(state: &Installer) {
    let tr = |key| translate(key, state.wizard.language);
    let page = &state.page;
    let (icon, title, caption) = match index(state) {
        0 => (
            "uflinux",
            mark("Welcome to UFlinux"),
            mark("Choose your language to get started."),
        ),
        1 => (
            "web-browser-symbolic",
            mark("Regional formats"),
            mark("Choose how dates, times and numbers appear."),
        ),
        2 => (
            "input-keyboard-symbolic",
            mark("Keyboard layout"),
            mark("Try your keyboard before entering a password."),
        ),
        3 => ("preferences-system-time-symbolic", mark("Time zone"), ""),
        4 => (
            "network-wireless-symbolic",
            mark("Connect to a network"),
            mark("Connect now to download apps, or continue offline."),
        ),
        5 => (
            "avatar-default-symbolic",
            mark("Create your account"),
            mark("Use at least eight characters for your password."),
        ),
        6 => (
            "preferences-desktop-theme-symbolic",
            mark("Personalize your desktop"),
            "",
        ),
        7 => (
            "view-app-grid-symbolic",
            mark("Software suites"),
            mark("Choose the apps you want. You can always add more later."),
        ),
        8 => (
            "object-select-symbolic",
            mark("Review your choices"),
            mark("Select a setting to change it."),
        ),
        _ if state.setup.done => (
            "object-select-symbolic",
            mark("You're all set"),
            mark("Your UFlinux desktop is ready."),
        ),
        _ => (
            "preferences-system-symbolic",
            mark("Getting ready"),
            mark("Keep your computer powered on until setup finishes."),
        ),
    };
    if index(state) != 3 {
        let image = gtk::Image::from_icon_name(icon);
        image.set_pixel_size(if index(state) == 0 { 92 } else { 36 });
        if index(state) != 0 {
            image.add_css_class("accent");
        }
        page.append(&image);
    }
    let heading = gtk::Label::builder()
        .label(tr(title))
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["title-1"])
        .build();
    page.append(&heading);
    if !caption.is_empty() {
        page.append(
            &gtk::Label::builder()
                .label(tr(caption))
                .wrap(true)
                .justify(gtk::Justification::Center)
                .css_classes(["dim-label"])
                .build(),
        );
    }
}

pub(super) fn editable_review_row(ui: &Ui, row: &adw::ActionRow, index: usize) {
    // Match the shared personal summary: language, region, layout, zone, account, personalization, apps.
    let Some(&(step, keyboard)) = [
        (0, false),
        (1, false),
        (1, true),
        (2, false),
        (4, false),
        (4, false),
        (5, false),
    ]
    .get(index) else {
        return; // Additional hardware notices are informational.
    };
    row.set_activatable(true);
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    let weak = Rc::downgrade(ui);
    row.connect_activated(move |_| {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        {
            let mut state = ui.borrow_mut();
            state.wizard.step = step;
            state.setup.keyboard = keyboard;
            state.setup.personalize = index == 5;
        }
        if step == 5 {
            software::probe(&ui);
        }
        render(&ui);
    });
}

pub(super) fn sign_in(ui: &Ui) {
    let mut state = ui.borrow_mut();
    state.next.set_sensitive(false);
    let user = state.wizard.account.user.clone();
    let password = std::mem::take(&mut state.wizard.account.password);
    let sender = state.sender.clone();
    std::thread::spawn(move || {
        let _ = sender.send_blocking(Update::SignedIn(open_desktop(&user, &password).is_ok()));
    });
}
