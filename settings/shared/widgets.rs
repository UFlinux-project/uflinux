//! Desktop controls and adapters for the pages shared with Settings.
#![allow(dead_code)]
#[path = "confirm.rs"]
mod confirm_sheet;
#[path = "icons.rs"]
mod icons;
use crate::app::App;
pub use crate::append::Append;
pub use confirm_sheet::confirm;
use gtk::prelude::*;
pub use icons::{device_icon, highlight_icon};
use std::rc::Rc;

/// The full-window chrome: header, error strip and the page stack with one
/// empty page per entry in `App::PAGES`.
pub struct Shell {
    pub window: gtk::Window,
    pub stack: gtk::Stack,
    pub banner: Banner,
}

#[path = "adwaita.rs"]
mod adwaita;
pub use adwaita::*;

pub fn column() -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, 8)
}
// Quick panels use the shared banner for feedback.
pub fn show_full_page(_window: &gtk::Window) {}

pub fn toast(_window: Option<&gtk::Window>, _message: &str) -> bool {
    false
}
/// A desktop dialog is a separate transient window. In the full Settings app
/// the corresponding dialog is embedded in the window.
#[derive(Clone)]
pub struct Dialog(gtk::ApplicationWindow);

/// A dialog that may already be gone. Cloneable, because a confirmation hands
/// one to its button and may be asked again after an answer that did nothing.
#[derive(Clone)]
pub struct WeakDialog(glib::WeakRef<gtk::ApplicationWindow>);

impl WeakDialog {
    pub fn upgrade(&self) -> Option<Dialog> {
        self.0.upgrade().map(Dialog)
    }
}

impl Dialog {
    pub fn present(&self) {
        self.0.present();
    }
    pub fn close(&self) {
        self.0.close();
    }
    /// Take the sheet away, whether or not the user was answering it.
    pub fn destroy(&self) {
        self.0.close();
    }
    pub fn downgrade(&self) -> WeakDialog {
        WeakDialog(self.0.downgrade())
    }
    pub fn set_height(&self, height: i32) {
        self.0.set_default_height(height);
    }
    pub fn set_title(&self, name: &str) {
        self.0.set_title(Some(name));
    }
    /// The control Enter answers through. A sheet whose entire job is one
    /// decision has to have one, or the fastest answer to it is missing.
    pub fn set_default(&self, widget: &impl IsA<gtk::Widget>) {
        self.0.set_default_widget(Some(widget));
    }
    /// The sheet went away, however the user dismissed it.
    pub fn on_close(&self, closed: impl Fn() + 'static) {
        self.0.connect_close_request(move |_| {
            closed();
            glib::Propagation::Proceed
        });
    }
}

/// A titled sheet and the box its contents go in.
pub fn dialog(app: &Rc<App>, name: &str) -> (Dialog, gtk::Box) {
    let window = gtk::ApplicationWindow::builder()
        .application(&app.application)
        .title(name)
        .default_width(560)
        .default_height(460)
        .modal(true)
        .build();
    window.add_css_class("uflinux-settings");
    if let Some(parent) = app.parent() {
        window.set_transient_for(Some(&parent));
    }
    let content = column();
    content.set_margin_start(20);
    content.set_margin_end(20);
    content.set_margin_top(20);
    content.set_margin_bottom(20);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&content)
        .build();
    window.set_child(Some(&scroller));
    (Dialog(window), content)
}

/// The scrollable column a page is built in: the box the page appends to, and
/// the widget the stack page holds.
pub fn page_body() -> (gtk::Box, gtk::Widget) {
    let content = column();
    content.set_margin_start(crate::metrics::PAGE_MARGIN_HORIZONTAL);
    content.set_margin_end(crate::metrics::PAGE_MARGIN_HORIZONTAL);
    content.set_margin_top(crate::metrics::PAGE_MARGIN_TOP);
    content.set_margin_bottom(crate::metrics::PAGE_MARGIN_BOTTOM);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .hexpand(true)
        .child(&content)
        .build();
    (content, scroller.upcast())
}

/// The in-flight indicator both backends pack at the top of the window: shown while the
/// shell waits for the daemon to answer a write, so that a control the shell has marked
/// insensitive and Busy says the same thing to a person looking at it as to an AT.
/// Hidden until then, and never measured, so it does not move the page under it.
pub fn busy_indicator(app: &Rc<App>) -> gtk::Spinner {
    let spinner = gtk::Spinner::new();
    spinner.set_halign(gtk::Align::End);
    spinner.set_valign(gtk::Align::Center);
    let waiting = tr("Applying…");
    spinner.set_tooltip_text(Some(&waiting));
    spinner.update_property(&[gtk::accessible::Property::Label(&waiting)]);
    app.add_busy_indicator(&spinner);
    spinner
}

/// The window frame, the error strip and the page stack. Every page starts empty
/// and is filled by `App::build_page` when it becomes visible; a page the user
/// leaves stays built until the cache of `PAGE_CACHE` of them fills up, so that
/// coming back keeps the scroll position and the selected row.
pub fn full_window(app: &Rc<App>) -> Shell {
    let window = gtk::ApplicationWindow::builder()
        .application(&app.application)
        .title(crate::widgets::tr("Settings"))
        .default_width(880)
        .default_height(640)
        .icon_name("preferences-system")
        .build();
    window.add_css_class("uflinux-settings");
    let root = column();
    root.set_spacing(0);
    let header = gtk::HeaderBar::new();
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some(&crate::widgets::tr("Search settings")));
    search.set_width_chars(18);
    search.set_hexpand(true);
    search.update_property(&[gtk::accessible::Property::Label(&crate::widgets::tr(
        "Search settings",
    ))]);
    header.pack_start(&search);
    header.pack_end(&busy_indicator(app));
    // The navigation sidebar is permanent, so the header's start slot holds the
    // search field. Pin the whole control set here instead of trusting the
    // environment: a theme or window manager with a "menu:close" default would
    // otherwise drop minimize and maximize.
    header.set_show_title_buttons(true);
    header.set_decoration_layout(Some(":minimize,maximize,close"));
    window.set_titlebar(Some(&header));
    let (banner, strip) = error_banner();
    root.append(&strip);
    let body = gtk::Paned::new(gtk::Orientation::Horizontal);
    body.set_vexpand(true);
    body.set_resize_start_child(false);
    body.set_shrink_start_child(false);
    let sidebar = column();
    sidebar.set_width_request(180);
    sidebar.add_css_class("sidebar");
    let stack = page_stack();
    let navigation = gtk::StackSidebar::new();
    navigation.set_stack(&stack);
    navigation.set_vexpand(true);
    sidebar.append(&navigation);
    body.set_start_child(Some(&sidebar));
    body.set_end_child(Some(&stack));
    body.set_position(200);
    root.append(&body);
    window.set_child(Some(&root));
    let weak = Rc::downgrade(app);
    stack.connect_visible_child_name_notify(move |stack| {
        if let Some(app) = weak.upgrade() {
            if let Some(page) = stack.visible_child_name() {
                app.build_page(&page);
            }
        }
    });
    let weak = Rc::downgrade(app);
    search.connect_search_changed(move |search| {
        if let Some(app) = weak.upgrade() {
            app.search_match(&search.text().to_lowercase());
        }
    });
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
fn page_stack() -> gtk::Stack {
    let stack = gtk::Stack::new();
    stack.set_hexpand(true);
    stack.set_vexpand(true);
    stack.set_transition_type(gtk::StackTransitionType::None);
    for (id, name, _) in crate::app::PAGES {
        let placeholder = column();
        placeholder.set_visible(true);
        stack.add_titled(&placeholder, Some(id), name);
        stack.page(&placeholder).set_visible(true);
    }
    stack
}
