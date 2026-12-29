//! Full Settings and installer controls. Compact panels use the shared flyout helpers.
#![allow(dead_code)]
#[path = "../../shared/confirm.rs"]
mod confirm_sheet;
#[path = "../../shared/icons.rs"]
mod icons;
use crate::app::{App, Surface};
pub use crate::append::Append;
use adw::prelude::*;
pub use confirm_sheet::confirm;
use gtk::glib;
pub use icons::{device_icon, highlight_icon};
use settings_core::*;
use std::rc::Rc;

#[cfg(not(uflinux_setup))]
use crate::app::{PAGES, mark};

#[cfg(not(uflinux_setup))]
const SIDEBAR_SECTIONS: &[(&str, &[&str])] = &[
    (
        mark("Connectivity"),
        &["network", "bluetooth", "remote-desktop"],
    ),
    (
        mark("Personalization"),
        &["appearance", "desktop", "tiling", "screen-capture"],
    ),
    (
        mark("Hardware"),
        &[
            "displays",
            "audio",
            "pointing-devices",
            "printing",
            "haptics",
            "graphics",
        ],
    ),
    (
        mark("System"),
        &[
            "ai",
            "power",
            "performance",
            "default-apps",
            "datetime",
            "language",
            "users",
            "about",
        ],
    ),
];

#[cfg(not(uflinux_setup))]
fn sidebar_pages() -> impl Iterator<Item = &'static str> {
    SIDEBAR_SECTIONS
        .iter()
        .flat_map(|(_, ids)| ids.iter().copied())
}

// Where each window's toasts go. The bindings do not expose libadwaita's
// `AdwToastable` interface, so a toast can only be handed to an
// `AdwToastOverlay`, and `full_window` puts one around the page area.
//
// The pair lives here rather than in `Object::set_data`, which stores no type
// information: reading it back is `unsafe` and a key collision is undefined
// behaviour, not a wrong answer. A registry also carries more than one window,
// which is what lets a confirmation be shown on the surface the action came from
// instead of always on the main window, behind whatever dialog covers it.
thread_local! {
    static TOASTS: std::cell::RefCell<Vec<(usize, glib::WeakRef<adw::ToastOverlay>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Records that `window` shows toasts in `overlay`, replacing any earlier
/// registration for that window and dropping any surface that has gone away.
pub fn register_toasts(window: &impl IsA<gtk::Window>, overlay: &adw::ToastOverlay) {
    let key = window.as_ref().as_ptr() as usize;
    TOASTS.with(|toasts| {
        let mut toasts = toasts.borrow_mut();
        toasts.retain(|(_, live)| live.upgrade().is_some());
        toasts.retain(|(other, _)| *other != key);
        toasts.push((key, overlay.downgrade()));
    });
}

/// The overlay that should carry a confirmation: `window`'s own when it has one,
/// otherwise the first registered one, which is the main window. A dialog the user
/// opened from a page has no overlay of its own, and the write it triggered is
/// confirmed on the window underneath it.
pub(crate) fn toast_overlay(window: Option<&gtk::Window>) -> Option<adw::ToastOverlay> {
    let wanted = window.map(|window| window.as_ptr() as usize);
    TOASTS.with(|toasts| {
        let toasts = toasts.borrow();
        toasts
            .iter()
            .find(|(key, _)| Some(*key) == wanted)
            .or_else(|| toasts.first())
            .and_then(|(_, overlay)| overlay.upgrade())
    })
}

/// The full-window chrome: header, error strip and the page stack with one
/// empty page per entry in `App::PAGES`.
pub struct Shell {
    pub window: gtk::Window,
    pub stack: gtk::Stack,
    pub banner: Banner,
}

#[path = "../../shared/adwaita.rs"]
mod adwaita;
pub use adwaita::*;

pub fn column() -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, 12)
}
/// Confirmation of a write, slid up from the bottom of the surface the user is
/// looking at. It says the write reached the service; what the service then did
/// is on the page, which refreshes from the same snapshot. The answer says whether
/// any surface took it: the desktop shell's quick panels have no toast overlay,
/// and a caller there confirms the write some other way rather than not at all.
pub fn toast(window: Option<&gtk::Window>, message: &str) -> bool {
    let Some(overlay) = toast_overlay(window) else {
        return false;
    };
    overlay.add_toast(adw::Toast::builder().title(tr(message).as_str()).build());
    true
}
/// A sheet that asks for something before the page continues: an `AdwDialog`,
/// which libadwaita presents inside the Settings window, complete with its own
/// header, title and close button, rather than as a second top-level.
#[derive(Clone)]
pub struct Dialog(adw::Dialog, Option<gtk::Window>);

/// A dialog that may already be gone. Cloneable, because a confirmation hands
/// one to its button and may be asked again after an answer that did nothing.
#[derive(Clone)]
pub struct WeakDialog(glib::WeakRef<adw::Dialog>, Option<gtk::Window>);

impl WeakDialog {
    pub fn upgrade(&self) -> Option<Dialog> {
        self.0
            .upgrade()
            .map(|dialog| Dialog(dialog, self.1.clone()))
    }
}

impl Dialog {
    pub fn present(&self) {
        self.0.present(self.1.as_ref());
    }
    pub fn close(&self) {
        self.0.close();
    }
    /// Take the sheet away. An `AdwDialog` belongs to its window and is shown
    /// again rather than destroyed, so this is the same as closing it.
    pub fn destroy(&self) {
        self.0.close();
    }
    pub fn downgrade(&self) -> WeakDialog {
        WeakDialog(self.0.downgrade(), self.1.clone())
    }
    pub fn set_height(&self, height: i32) {
        self.0.set_content_height(height);
    }
    pub fn set_title(&self, name: &str) {
        self.0.set_title(name);
    }
    /// The control Enter answers through. A sheet whose entire job is one
    /// decision has to have one, or the fastest answer to it is missing.
    pub fn set_default(&self, widget: &impl IsA<gtk::Widget>) {
        self.0.set_default_widget(Some(widget));
    }
    /// The sheet went away, however the user dismissed it.
    pub fn on_close(&self, closed: impl Fn() + 'static) {
        self.0.connect_closed(move |_| closed());
    }
}

/// A titled sheet and the box its contents go in.
pub fn dialog(app: &Rc<App>, name: &str) -> (Dialog, gtk::Box) {
    let content = column();
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.set_margin_top(6);
    content.set_margin_bottom(6);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&content)
        .build();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&scroller));
    let dialog = adw::Dialog::builder()
        .title(name)
        .content_width(520)
        .content_height(420)
        .child(&view)
        .build();
    (Dialog(dialog, app.parent()), content)
}

/// The in-flight indicator the window header packs: shown while the shell waits for the
/// daemon to answer a write, so that a control the shell has marked insensitive and Busy
/// says the same thing to a person looking at it as to an AT. Hidden until then. The
/// installer's copy of this file has a window of its own and no daemon to wait for.
#[cfg(not(uflinux_setup))]
pub fn busy_indicator(app: &Rc<App>) -> gtk::Spinner {
    let spinner = gtk::Spinner::new();
    spinner.set_valign(gtk::Align::Center);
    let waiting = tr("Applying…");
    spinner.set_tooltip_text(Some(&waiting));
    spinner.update_property(&[gtk::accessible::Property::Label(&waiting)]);
    app.add_busy_indicator(&spinner);
    spinner
}

/// The scrollable column a page is built in: the box the page appends to, and
/// the widget the stack page holds. A clamp keeps a group's lines to a readable
/// width on a wide window, which a plain box lets run to the horizon.
pub fn page_body() -> (gtk::Box, gtk::Widget) {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 16);
    content.set_widget_name("page-content");
    content.set_margin_start(crate::metrics::PAGE_MARGIN_HORIZONTAL);
    content.set_margin_end(crate::metrics::PAGE_MARGIN_HORIZONTAL);
    content.set_margin_top(crate::metrics::PAGE_MARGIN_TOP);
    content.set_margin_bottom(crate::metrics::PAGE_MARGIN_BOTTOM);
    let clamp = adw::Clamp::builder()
        .maximum_size(700)
        .tightening_threshold(540)
        .child(&content)
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .hexpand(true)
        .child(&clamp)
        .build();
    (content, scroller.upcast())
}

/// The window frame, the error strip and the page stack. Every page starts empty
/// and is filled by `App::build_page` when it becomes visible.
#[cfg(not(uflinux_setup))]
pub fn full_window(app: &Rc<App>) -> Shell {
    let window = adw::ApplicationWindow::builder()
        .application(&app.application)
        .title(crate::widgets::tr("Settings"))
        .default_width(960)
        .default_height(680)
        .icon_name("preferences-system")
        .build();
    // No `uflinux-settings` class here: the stylesheet that class pulls in draws
    // the hand-built cards, rows and banners of the desktop shell's copy of these
    // pages, and libadwaita draws all of those itself. The class stays on the
    // quick panels, which are still hand-built in both interfaces.
    window.set_widget_name("settings-window");
    let view = adw::ToolbarView::new();
    let (banner, strip) = error_banner();
    let header = adw::HeaderBar::new();
    // The in-flight indicator lives in the header, where a widget appearing changes
    // nothing around it.
    header.pack_end(&busy_indicator(app));
    view.add_top_bar(&header);
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some(&tr("Search settings")));
    search.set_width_chars(10);
    search.set_hexpand(true);
    search.update_property(&[gtk::accessible::Property::Label(&crate::widgets::tr(
        "Search settings",
    ))]);
    let stack = page_stack();
    let navigation = adw::Sidebar::new();
    navigation.set_vexpand(true);
    for &(title, ids) in SIDEBAR_SECTIONS {
        let section = adw::SidebarSection::new();
        section.set_title(Some(&tr(title)));
        for &id in ids {
            let (_, name, _) = PAGES
                .iter()
                .find(|(page, _, _)| *page == id)
                .expect("sidebar item has a settings page");
            let item = adw::SidebarItem::builder()
                .title(tr(name))
                .icon_name(page_icon(id))
                .build();
            if id == "bluetooth" {
                app.bluetooth_item.set(Some(&item));
                item.set_visible(app.state.borrow().bluetooth.available);
            }
            if id == "haptics" {
                app.haptics_item.set(Some(&item));
                item.set_visible(app.state.borrow().haptics.visible());
            }
            section.append(item);
        }
        navigation.append(section);
    }
    navigation.set_selected(0);
    let sidebar_list = gtk::ScrolledWindow::builder()
        .child(&navigation)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    let results = gtk::Stack::new();
    results.set_vhomogeneous(false);
    results.set_hhomogeneous(false);
    results.add_named(&sidebar_list, Some("pages"));
    results.set_vexpand(true);
    let sidebar_header = adw::HeaderBar::new();
    sidebar_header.set_title_widget(Some(&search));
    let sidebar = adw::ToolbarView::new();
    sidebar.add_css_class("settings-sidebar");
    sidebar.add_top_bar(&sidebar_header);
    sidebar.set_content(Some(&results));
    let sidebar_page = adw::NavigationPage::new(&sidebar, &tr("Settings"));
    let toasts = adw::ToastOverlay::new();
    view.set_content(Some(&stack));
    // The page the navigation history opens on is the settings root, whatever the
    // stack behind it shows; `stack_connect` retitles it as the stack changes.
    let root = adw::NavigationPage::with_tag(&view, &tr("Settings"), "root");
    let history = adw::NavigationView::new();
    history.add(&root);
    let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
    frame.append(&strip);
    history.set_vexpand(true);
    frame.append(&history);
    toasts.set_child(Some(&frame));
    let content_page = adw::NavigationPage::new(&toasts, &tr("Settings"));
    let split = adw::NavigationSplitView::builder()
        .sidebar(&sidebar_page)
        .content(&content_page)
        .min_sidebar_width(settings_core::desktop::SIDEBAR_MIN)
        .max_sidebar_width(settings_core::desktop::SIDEBAR_MAX)
        .show_content(true)
        .build();
    window.set_content(Some(&split));
    window.set_size_request(320, 420);
    let breakpoint = adw::Breakpoint::new(
        adw::BreakpointCondition::parse(settings_core::desktop::COMPACT_WIDTH)
            .expect("valid breakpoint"),
    );
    breakpoint.add_setter(&split, "collapsed", Some(&true.to_value()));
    breakpoint.add_setter(
        &navigation,
        "mode",
        Some(&adw::SidebarMode::Page.to_value()),
    );
    window.add_breakpoint(breakpoint);
    let sidebar_action = gtk::gio::SimpleAction::new("sidebar", None);
    let target = split.downgrade();
    sidebar_action.connect_activate(move |_, _| {
        if let Some(split) = target.upgrade() {
            if split.is_collapsed() {
                split.set_show_content(!split.shows_content());
            } else if let Some(sidebar) = split.sidebar() {
                sidebar.child_focus(gtk::DirectionType::TabForward);
            }
        }
    });
    window.add_action(&sidebar_action);
    app.application
        .set_accels_for_action("win.sidebar", &["F9"]);
    register_toasts(&window, &toasts);
    let weak = Rc::downgrade(app);
    let layout = split.downgrade();
    let pages = stack.downgrade();
    navigation.connect_selected_notify(move |navigation| {
        if let (Some(app), Some(split), Some(stack), Some(id)) = (
            weak.upgrade(),
            layout.upgrade(),
            pages.upgrade(),
            sidebar_pages().nth(navigation.selected() as usize),
        ) && !split.is_collapsed()
            && stack.visible_child_name().as_deref() != Some(id)
        {
            app.open_page(id);
        }
    });
    let weak = Rc::downgrade(app);
    let entry = search.downgrade();
    navigation.connect_activated(move |_, position| {
        if let (Some(app), Some(id)) = (weak.upgrade(), sidebar_pages().nth(position as usize)) {
            if let Some(entry) = entry.upgrade() {
                entry.set_text("");
            }
            app.open_page(id);
        }
    });
    crate::search::install(app, &window, &split, &search, &results);
    stack_connect(app, &stack, &navigation, &root);
    let weak = Rc::downgrade(app);
    window.connect_close_request(move |_| {
        if let Some(app) = weak.upgrade() {
            app.close_full();
        }
        glib::Propagation::Proceed
    });
    Shell {
        window: window.upcast(),
        stack,
        banner,
    }
}

/// One empty page per entry in `App::PAGES`, shared by both backends.
#[cfg(not(uflinux_setup))]
fn page_stack() -> gtk::Stack {
    let stack = gtk::Stack::new();
    stack.set_hexpand(true);
    stack.set_vexpand(true);
    stack.set_transition_type(gtk::StackTransitionType::None);
    for (id, name, _) in PAGES {
        let placeholder = gtk::Box::new(gtk::Orientation::Vertical, 0);
        stack.add_titled(&placeholder, Some(id), name);
        stack.page(&placeholder).set_visible(true);
    }
    stack
}

/// Pages are built on entry and kept for the last `PAGE_CACHE` of them, so that
/// leaving a page and coming back keeps the scroll position, the expanded row and
/// the selection; see `App::build_page`. The
/// sidebar selection and the header title follow the stack, so `--page`, a
/// search and a quick panel's "Settings…" button all land highlighted.
#[cfg(not(uflinux_setup))]
fn stack_connect(
    app: &Rc<App>,
    stack: &gtk::Stack,
    navigation: &adw::Sidebar,
    content_page: &adw::NavigationPage,
) {
    let sidebar = navigation.downgrade();
    let content_page = content_page.downgrade();
    stack.connect_visible_child_name_notify(move |stack| {
        let Some(name) = stack.visible_child_name() else {
            return;
        };
        if let Some(list) = sidebar.upgrade()
            && let Some(index) = sidebar_pages().position(|id| id == name)
        {
            list.set_selected(index as u32);
        }
        if let Some(page) = content_page.upgrade()
            && let Some(child) = stack.visible_child()
            && let Some(title) = stack.page(&child).title()
        {
            page.set_title(&tr(&title));
        }
    });
    let weak = Rc::downgrade(app);
    stack.connect_visible_child_name_notify(move |stack| {
        if let Some(app) = weak.upgrade() {
            if let Some(page) = stack.visible_child_name() {
                app.build_page(&page);
            }
        }
    });
}

/// Reveal the selected page even when a deep link points to the current stack child.
#[cfg(not(uflinux_setup))]
pub fn show_full_page(window: &gtk::Window) {
    if let Some(split) = window
        .downcast_ref::<adw::ApplicationWindow>()
        .and_then(|window| window.content())
        .and_downcast::<adw::NavigationSplitView>()
    {
        if let Some(sidebar) = split.sidebar()
            && let Some(entry) = find_widget::<gtk::SearchEntry>(sidebar.upcast_ref())
        {
            entry.set_text("");
        }
        if let Some(content) = split.content()
            && let Some(history) = find_widget::<adw::NavigationView>(content.upcast_ref())
        {
            history.pop_to_tag("root");
        }
        split.set_show_content(true);
    }
}

pub fn page_icon(id: &str) -> &'static str {
    match id {
        "network" => "network-wired-symbolic",
        "bluetooth" => "bluetooth-active-symbolic",
        "haptics" => "input-gaming-symbolic",
        "displays" => "video-display-symbolic",
        "audio" => "audio-speakers-symbolic",
        "ai" => "tools-wizard",
        "power" => "battery-full-symbolic",
        "performance" => "power-profile-performance-symbolic",
        "default-apps" => "application-x-executable-symbolic",
        "datetime" => "preferences-system-time-symbolic",
        "language" => "preferences-desktop-locale-symbolic",
        "users" => "system-users-symbolic",
        "appearance" => "preferences-desktop-wallpaper-symbolic",
        "desktop" => "video-display-symbolic",
        "tiling" => "view-grid-symbolic",
        "pointing-devices" => "input-mouse-symbolic",
        "screen-capture" => "camera-photo-symbolic",
        "remote-desktop" => "preferences-desktop-remote-desktop-symbolic",
        "printing" => "printer-symbolic",
        "graphics" => "uflinux-menu-gpu-symbolic",
        "about" => "help-about-symbolic",
        _ => "preferences-system-symbolic",
    }
}

pub fn find_widget<T: IsA<gtk::Widget>>(root: &gtk::Widget) -> Option<T> {
    if let Ok(widget) = root.clone().downcast::<T>() {
        return Some(widget);
    }
    let mut child = root.first_child();
    while let Some(w) = child {
        if let Some(found) = find_widget(&w) {
            return Some(found);
        }
        child = w.next_sibling();
    }
    None
}

pub fn group(parent: &gtk::Box, name: &str) -> Group {
    let group = group_box(name);
    parent.append(&group);
    group
}

pub fn icon(name: &str, size: i32) -> gtk::Image {
    let image = gtk::Image::from_icon_name(name);
    image.set_pixel_size(size);
    image
}

pub fn info(name: &str, subtitle: &str, symbol: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .use_markup(false)
        .title(tr(name))
        .subtitle(tr(subtitle))
        .build();
    if !symbol.is_empty() {
        row.add_prefix(&device_icon(symbol, false));
    }
    row
}

pub fn actions() -> adw::WrapBox {
    adw::WrapBox::builder()
        .child_spacing(8)
        .line_spacing(8)
        .build()
}

pub fn primary(button: &gtk::Button) {
    button.add_css_class("suggested-action");
    button.set_halign(gtk::Align::End);
}

#[cfg(not(uflinux_setup))]
pub fn subpage(
    app: &Rc<App>,
    group: &Group,
    title: &'static str,
    detail: &'static str,
    symbol: &str,
    build: impl Fn(&Rc<App>, &gtk::Box) + 'static,
) -> adw::ActionRow {
    let row = info(title, detail, symbol);
    row.set_activatable(true);
    row.add_css_class("subpage");
    row.add_suffix(&icon("go-next-symbolic", 16));
    let weak = Rc::downgrade(app);
    row.connect_activated(move |row| {
        let Some(app) = weak.upgrade() else { return };
        let Some(nav) = row
            .ancestor(adw::NavigationView::static_type())
            .and_downcast::<adw::NavigationView>()
        else {
            return;
        };
        let (body, scroll) = page_body();
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&scroll));
        let page = adw::NavigationPage::new(&view, &tr(title));
        app.bind_subpage(&page, || build(&app, &body));
        nav.push(&page);
    });
    group.add(&row);
    row
}

pub fn summary(
    app: &Rc<App>,
    parent: &gtk::Box,
    title: &str,
    symbol: &str,
    active: fn(&Snapshot) -> bool,
) -> (gtk::Box, gtk::Label) {
    let area = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    area.set_widget_name(title);
    let image = device_icon(symbol, false);
    image.set_pixel_size(22);
    let target = image.downgrade();
    app.bind_for(Surface::Full, &image, move |s| {
        if let Some(icon) = target.upgrade() {
            highlight_icon(&icon, active(s));
        }
    });
    area.append(&image);
    let labels = gtk::Box::new(gtk::Orientation::Vertical, 2);
    labels.set_hexpand(true);
    let heading = gtk::Label::builder()
        .label(tr(title))
        .css_classes(["summary-title"])
        .xalign(0.)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .accessible_role(gtk::AccessibleRole::Heading)
        .build();
    labels.append(&heading);
    let text = description(NO_TEXT);
    labels.append(&text);
    area.append(&labels);
    parent.append(&area);
    (area, text)
}
