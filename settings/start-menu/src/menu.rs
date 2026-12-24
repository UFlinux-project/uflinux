//! ArcMenu-inspired launcher. All UI and subscriptions are scoped to this window.
use crate::{
    app::App,
    catalog::{self, Catalog, Entry},
    panel::{PANEL_BUTTON_WIDTH, SEARCH_BOX_MIN_WIDTH, SEARCH_WIDTH},
    start_search::{Hit, Search},
    widgets::{self, NO_TEXT, tr},
};
use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::{
    cell::{Cell, OnceCell, RefCell},
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    time::Instant,
};

const BAR_HEIGHT: i32 = crate::popup::PANEL_HEIGHT;
const SEARCH_HEIGHT: i32 = 30;

#[derive(Clone, PartialEq, Eq)]
enum Row {
    App(std::sync::Arc<Entry>),
    File(Hit),
}

struct SearchUi {
    entry: gtk::SearchEntry,
    status: gtk::Label,
    retry: gtk::Button,
    dedicated: Option<Rc<DedicatedSearch>>,
    indexed: Rc<Search>,
    available: Cell<bool>,
    selection_explicit: Cell<bool>,
    probe: RefCell<Option<glib::JoinHandle<()>>>,
    details_handler: Cell<Option<glib::SignalHandlerId>>,
}

impl SearchUi {
    fn scope(&self) -> Option<glib::GString> {
        self.dedicated.as_ref()?.stack.visible_child_name()
    }
}

struct DedicatedSearch {
    header: gtk::Box,
    filters: adw::InlineViewSwitcher,
    stack: adw::ViewStack,
    files_page: adw::ViewStackPage,
    label_width: Cell<i32>,
    more: gtk::MenuButton,
    popup: gtk::Popover,
    details: gtk::Box,
    image: gtk::Image,
    name: gtk::Label,
    description: gtk::Label,
    actions: gtk::Box,
    new_window: gtk::Button,
    pin: gtk::Button,
    unpin: gtk::Button,
    folder: gtk::Button,
}

impl DedicatedSearch {
    fn new(menu: &Menu) -> Self {
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        // Only the scope changes. Use the stack as the switcher's selection
        // model and keep one stable, accessible results list below it.
        let stack = adw::ViewStack::builder().enable_transitions(false).build();
        let page = |id: &str, name: &str, icon: &str| {
            stack.add_titled_with_icon(
                &gtk::Box::new(gtk::Orientation::Vertical, 0),
                Some(id),
                &tr(name),
                icon,
            )
        };
        page("all", mark("All"), "system-search-symbolic");
        page("apps", mark("Apps"), "view-grid-symbolic");
        let files_page = page("files", mark("Files"), "folder-symbolic");
        let filters = adw::InlineViewSwitcher::builder()
            .stack(&stack)
            .css_classes(["round"])
            .display_mode(adw::InlineViewSwitcherDisplayMode::Both)
            .homogeneous(true)
            .can_shrink(true)
            .hexpand(true)
            .build();
        let weak = menu.me.clone();
        stack.connect_visible_child_name_notify(move |_| {
            if let Some(menu) = weak.upgrade()
                && let Some(search) = menu.search()
            {
                search.selection_explicit.set(false);
                menu.query(&search);
                menu.rebuild();
                search.entry.grab_focus();
            }
        });
        header.append(&filters);
        let popup = gtk::Popover::builder().has_arrow(false).build();
        popup.add_css_class("launcher-popover");
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text(tr("More options"))
            .css_classes(["flat", "circular"])
            .popover(&popup)
            .build();
        more.update_property(&[gtk::accessible::Property::Label(&tr("More options"))]);
        header.append(&more);

        let details = widgets::column();
        details.add_css_class("search-details");
        let image = gtk::Image::new();
        image.set_pixel_size(64);
        image.set_margin_top(12);
        details.append(&image);
        let name = gtk::Label::new(None);
        name.add_css_class("title-3");
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name.set_max_width_chars(24);
        details.append(&name);
        let description = widgets::description(NO_TEXT);
        description.set_xalign(0.5);
        description.set_justify(gtk::Justification::Center);
        description.set_max_width_chars(28);
        description.set_lines(3);
        description.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        details.append(&description);

        // A single set of actions moves between the details pane and the
        // narrow menu. Resolve the selection when invoked, including after
        // asynchronous result updates or a pin change.
        let actions = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let action = |title, icon, invoke: fn(&Rc<Menu>)| {
            let button = shortcut(title, icon);
            let weak = menu.me.clone();
            button.connect_clicked(move |_| {
                if let Some(menu) = weak.upgrade() {
                    if let Some(search) = menu.search()
                        && let Some(ui) = &search.dedicated
                    {
                        ui.more.popdown();
                    }
                    invoke(&menu);
                }
            });
            actions.append(&button);
            button
        };
        action(
            mark("Open"),
            "uflinux-menu-media-playback-start-symbolic",
            Menu::launch_selected,
        );
        let new_window = action(
            mark("New window"),
            "uflinux-menu-new-window-symbolic",
            |menu| {
                if let Some(Row::App(app)) = menu.selected_row()
                    && app.new_window
                    && let Some(info) =
                        gio_unix::DesktopAppInfo::new(&app.id).filter(|i| i.should_show())
                {
                    let context = crate::graphics::launch_context(
                        &gtk::prelude::WidgetExt::display(&menu.window),
                    );
                    crate::graphics::prepare(info).launch_action("new-window", Some(&context));
                    menu.hide();
                }
            },
        );
        let toggle = |menu: &Rc<Menu>| {
            if let Some(Row::App(entry)) = menu.selected_row()
                && let Some(panel) = menu.app.upgrade().and_then(|a| a.panel.borrow().clone())
            {
                panel.toggle_pin(&entry.id);
                menu.show_details();
            }
        };
        let pin = action(
            mark("Pin to taskbar"),
            "uflinux-menu-view-pin-symbolic",
            toggle,
        );
        let unpin = action(
            mark("Unpin from taskbar"),
            "uflinux-menu-list-remove-symbolic",
            toggle,
        );
        let folder = action(
            mark("Open containing folder"),
            "uflinux-menu-folder-open-symbolic",
            |menu| {
                if let Some(Row::File(hit)) = menu.selected_row()
                    && let Some(dir) = Path::new(&hit.path).parent()
                {
                    let context = crate::graphics::launch_context(
                        &gtk::prelude::WidgetExt::display(&menu.window),
                    );
                    let uri = gio::File::for_path(dir).uri();
                    glib::spawn_future_local(async move {
                        let _ = crate::graphics::open_uri(&uri, &context).await;
                    });
                    menu.hide();
                }
            },
        );
        popup.set_child(Some(&actions));
        details.set_visible(false);
        Self {
            header,
            filters,
            stack,
            files_page,
            label_width: Cell::new(0),
            more,
            popup,
            details,
            image,
            name,
            description,
            actions,
            new_window,
            pin,
            unpin,
            folder,
        }
    }

    fn set_wide(&self, wide: bool) {
        self.more.popdown();
        self.more.set_visible(!wide);
        if wide {
            self.popup.set_child(None::<&gtk::Widget>);
            self.details.append(&self.actions);
        } else {
            self.details.remove(&self.actions);
            self.popup.set_child(Some(&self.actions));
            self.image.clear();
        }
    }

    fn set_files(&self, files: bool) {
        if !files && self.stack.visible_child_name().as_deref() == Some("files") {
            self.stack.set_visible_child_name("all");
        }
        self.files_page.set_visible(files);
        self.label_width.set(0);
    }

    fn fit_filters(&self, width: i32) {
        use adw::InlineViewSwitcherDisplayMode::{Both, Icons};
        // Measure the translated labels at their actual font size. Keep the
        // full width while in icon mode so resizing doesn't oscillate.
        if self.label_width.get() == 0 {
            self.filters.set_display_mode(Both);
            self.label_width
                .set(self.filters.measure(gtk::Orientation::Horizontal, -1).1);
        }
        let actions = if self.more.get_visible() {
            self.more.measure(gtk::Orientation::Horizontal, -1).1 + self.header.spacing()
        } else {
            0
        };
        self.filters
            .set_display_mode(if width - actions < self.label_width.get() {
                Icons
            } else {
                Both
            });
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Layout {
    width: i32,
    height: i32,
    dedicated: bool,
    search_offset: Option<i32>,
}

pub struct Menu {
    pub window: gtk::ApplicationWindow,
    output: RefCell<String>,
    app: Weak<App>,
    card: gtk::Box,
    fade: crate::popup::CardFade,
    dedicated: Cell<bool>,
    dragging: Cell<bool>,
    prefs: RefCell<settings_core::desktop::Desktop>,
    left: gtk::Box,
    right: gtk::Overlay,
    profile: gtk::MenuButton,
    me: Weak<Menu>,
    root: gtk::Overlay,
    search: RefCell<Option<Rc<SearchUi>>>,
    store: gio::ListStore,
    selection: gtk::SingleSelection,
    view: gtk::ListView,
    scroll: gtk::ScrolledWindow,
    empty: OnceCell<adw::StatusPage>,
    search_controls: OnceCell<Rc<DedicatedSearch>>,
    heading: gtk::Label,
    browse: gtk::Button,
    error: gtk::Label,
    catalog: RefCell<Rc<Catalog>>,
    all: Cell<bool>,
    loaded: Cell<bool>,
    closed: Cell<bool>,
    presentation: Cell<u64>,
    pending_paint: Cell<Option<Instant>>,
    layout: Cell<Option<Layout>>,
    busy: Cell<bool>,
    confirm: RefCell<Option<gtk::Box>>,
    confirmation_host: gtk::Box,
    monitor: RefCell<Option<(gtk::gdk::Monitor, glib::SignalHandlerId)>>,
}
// The list factory also binds offscreen rows for layout. Resolve icons
// only while mapped, including when a mapped row is recycled.
fn row_icon(image: &gtk::Image, entry: &Row) {
    match entry {
        Row::App(app) => {
            if let Ok(icon) = gio::Icon::for_string(&app.icon) {
                image.set_from_gicon(&icon);
            } else {
                image.set_icon_name(Some("application-x-executable"));
            }
        }
        Row::File(hit) => {
            if hit.kind == "dir" {
                image.set_icon_name(Some("folder"));
            } else if let Some(mime) = &hit.mime {
                image.set_from_gicon(&gio::content_type_get_icon(mime));
            } else {
                image.set_icon_name(Some("text-x-generic"));
            }
        }
    }
}

fn icon_button(name: &str, icon: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tr(name))
        .build();
    button.update_property(&[gtk::accessible::Property::Label(&tr(name))]);
    button
}
fn shortcut(name: &str, icon: &str) -> gtk::Button {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.append(&gtk::Image::from_icon_name(icon));
    let label = gtk::Label::new(Some(&tr(name)));
    label.set_xalign(0.0);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_hexpand(true);
    row.append(&label);
    let button = gtk::Button::builder().child(&row).build();
    button.update_property(&[gtk::accessible::Property::Label(&tr(name))]);
    button.add_css_class("start-shortcut");
    button.add_css_class("flat");
    button
}
impl Menu {
    pub fn new(app: &Rc<App>, output: String) -> Rc<Self> {
        let window = gtk::ApplicationWindow::builder()
            .application(&app.application)
            .title(crate::tr("Start menu"))
            .decorated(false)
            .resizable(false)
            .default_width(536)
            .default_height(624)
            .build();
        window.add_css_class("uflinux-start-menu");
        window.add_css_class("start-shell");
        if gtk4_layer_shell::is_supported() {
            window.set_resizable(true);
            window.set_default_size(0, 0);
            window.init_layer_shell();
            window.set_namespace(Some("uflinux-start-menu"));
            window.set_layer(Layer::Overlay);
            window.set_exclusive_zone(-1);
            window.set_keyboard_mode(KeyboardMode::None);
            for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
                window.set_anchor(edge, true);
            }
            crate::popup::select_monitor(&window, &output);
        } else if uflinux_settings_daemon::compositor::active() {
            window.set_title(Some(&format!("uflinux:menu:{output}")));
        }
        let root = gtk::Overlay::new();
        let empty = gtk::Box::new(gtk::Orientation::Vertical, 0);
        empty.set_hexpand(true);
        empty.set_vexpand(true);
        root.set_child(Some(&empty));
        let card = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        card.add_css_class("start-card");
        card.add_css_class("uflinux-popup-card");
        card.set_halign(gtk::Align::Start);
        card.set_valign(gtk::Align::End);
        card.set_margin_start(8);
        card.set_margin_end(8);
        card.set_margin_bottom(crate::popup::PANEL_INSET);
        root.add_overlay(&card);
        window.set_child(Some(&root));
        let left = gtk::Box::new(gtk::Orientation::Vertical, 8);
        left.set_hexpand(true);
        let heading = gtk::Label::new(Some(&tr("Favorites")));
        heading.set_ellipsize(gtk::pango::EllipsizeMode::End);
        heading.set_xalign(0.0);
        heading.add_css_class("heading");
        heading.add_css_class("start-heading");
        left.append(&heading);
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::SingleSelection::new(Some(store.clone()));
        let factory = gtk::SignalListItemFactory::new();
        let owner = Rc::new(RefCell::new(Weak::<Menu>::new()));
        let rows = owner.clone();
        factory.connect_setup(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            row.add_css_class("start-app-row");
            let image = gtk::Image::new();
            image.set_pixel_size(28);
            image.set_size_request(28, 28);
            let weak = item.downgrade();
            image.connect_map(move |image| {
                if let Some(item) = weak.upgrade()
                    && let Some(data) = item.item().and_downcast::<glib::BoxedAnyObject>()
                {
                    row_icon(image, &data.borrow::<Row>());
                }
            });
            image.connect_unmap(|image| image.clear());
            row.append(&image);
            let label = gtk::Label::new(None);
            label.set_xalign(0.0);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_hexpand(true);
            let labels = gtk::Box::new(gtk::Orientation::Vertical, 0);
            labels.set_hexpand(true);
            // Center both one-line and two-line labels against the icon.
            labels.set_valign(gtk::Align::Center);
            labels.append(&label);
            row.append(&labels);
            let weak = item.downgrade();
            app_source(&row, rows.clone(), move || {
                let object = weak
                    .upgrade()?
                    .item()?
                    .downcast::<glib::BoxedAnyObject>()
                    .ok()?;
                match &*object.borrow::<Row>() {
                    Row::App(app) => Some((app.id.clone(), app.icon.clone())),
                    Row::File(_) => None,
                }
            });
            item.set_child(Some(&row));
        });
        factory.connect_bind(|_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let object = item.item().and_downcast::<glib::BoxedAnyObject>().unwrap();
            let entry = object.borrow::<Row>();
            let row = item.child().and_downcast::<gtk::Box>().unwrap();
            let image = row.first_child().and_downcast::<gtk::Image>().unwrap();
            let labels = row.last_child().and_downcast::<gtk::Box>().unwrap();
            let label = labels.first_child().and_downcast::<gtk::Label>().unwrap();
            if image.is_mapped() {
                row_icon(&image, &entry);
            }
            let (name, description) = match &*entry {
                Row::App(app) => (app.name.as_str(), app.description.clone()),
                Row::File(hit) => {
                    let parent = Path::new(&hit.path)
                        .parent()
                        .map(|path| {
                            path.strip_prefix(glib::home_dir())
                                .map(|relative| Path::new("~").join(relative).display().to_string())
                                .unwrap_or_else(|_| path.display().to_string())
                        })
                        .unwrap_or_default();
                    let detail = gtk::Label::new(Some(&parent));
                    detail.set_xalign(0.0);
                    detail.set_ellipsize(gtk::pango::EllipsizeMode::Start);
                    detail.add_css_class("dim-label");
                    labels.append(&detail);
                    (hit.name.as_str(), parent)
                }
            };
            label.set_text(name);
            row.set_tooltip_text(Some(&format!("{name}\n{description}")));
            row.update_property(&[gtk::accessible::Property::Label(name)]);
        });
        factory.connect_unbind(|_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            if let Some(row) = item.child().and_downcast::<gtk::Box>() {
                if let Some(image) = row.first_child().and_downcast::<gtk::Image>() {
                    image.clear();
                }
                if let Some(labels) = row.last_child().and_downcast::<gtk::Box>()
                    && let Some(detail) =
                        labels.first_child().and_then(|label| label.next_sibling())
                {
                    labels.remove(&detail);
                }
                row.set_tooltip_text(None);
            }
        });
        let view = gtk::ListView::new(Some(selection.clone()), Some(factory));
        view.set_single_click_activate(true);
        view.add_css_class("start-apps");
        view.update_property(&[gtk::accessible::Property::Label(&tr("Applications"))]);
        let scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .min_content_height(64)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&view)
            .build();
        left.append(&scroll);
        let error = widgets::description(NO_TEXT);
        error.add_css_class("error");
        error.set_lines(3);
        error.set_ellipsize(gtk::pango::EllipsizeMode::End);
        error.set_visible(false);
        left.append(&error);
        let browse = shortcut(mark("All Applications"), "go-next-symbolic");
        browse.set_tooltip_text(Some(&tr("All Applications")));
        left.append(&browse);
        card.append(&left);
        let right = gtk::Box::new(gtk::Orientation::Vertical, 4);
        right.add_css_class("start-places");
        let places = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let account = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let name = glib::real_name();
        let name = name.to_string_lossy();
        let login = glib::user_name();
        let login = login.to_string_lossy();
        let name = if name.is_empty() || name == "Unknown" {
            &login
        } else {
            &name
        };
        let avatar = gtk::Image::from_icon_name("avatar-default-symbolic");
        avatar.set_pixel_size(32);
        account.append(&avatar);
        let username = gtk::Label::new(Some(name));
        username.set_ellipsize(gtk::pango::EllipsizeMode::End);
        username.set_max_width_chars(14);
        username.set_xalign(0.0);
        username.set_hexpand(true);
        account.append(&username);
        let profile = gtk::MenuButton::builder()
            .child(&account)
            .always_show_arrow(true)
            .css_classes(["flat", "start-profile"])
            .tooltip_text(name.as_ref())
            .build();
        profile.update_property(&[
            gtk::accessible::Property::Label(&tr("User menu")),
            gtk::accessible::Property::Description(name),
        ]);
        right.append(&profile);
        right.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        places.add_css_class("start-folders");
        let right_scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .min_content_height(64)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&places)
            .build();
        right.append(&right_scroll);
        let power_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        power_row.set_halign(gtk::Align::End);
        let actions = [
            (mark("Suspend"), "system-suspend-symbolic", "Suspend"),
            settings_core::power::SESSION_RESTART,
            settings_core::power::SESSION_SHUTDOWN,
        ];
        let power_buttons = actions
            .iter()
            .map(|(name, icon, _)| {
                let b = icon_button(name, &format!("uflinux-menu-{icon}"));
                b.add_css_class("start-power");
                b.add_css_class("circular");
                power_row.append(&b);
                b
            })
            .collect::<Vec<_>>();
        right.append(&power_row);
        let right_overlay = gtk::Overlay::new();
        // Keep the places column at its natural width as search controls come and go.
        right_overlay.set_hexpand(false);
        right_overlay.set_child(Some(&right));
        let confirmation_host = widgets::column();
        confirmation_host.set_visible(false);
        confirmation_host.set_valign(gtk::Align::End);
        confirmation_host.set_margin_bottom(44);
        confirmation_host.add_css_class("start-confirmation");
        right_overlay.add_overlay(&confirmation_host);
        card.append(&right_overlay);
        let menu = Rc::new_cyclic(|me| Self {
            me: me.clone(),
            dragging: Cell::new(false),
            left,
            right: right_overlay,
            profile,
            prefs: Default::default(),
            dedicated: Cell::new(false),
            window,
            output: RefCell::new(output),
            app: Rc::downgrade(app),
            card,
            fade: Default::default(),
            root,
            search: RefCell::new(None),
            store,
            selection,
            view,
            scroll,
            empty: OnceCell::new(),
            search_controls: OnceCell::new(),
            heading,
            browse,
            error,
            catalog: RefCell::default(),
            all: Cell::new(false),
            loaded: Cell::new(false),
            closed: Cell::new(false),
            presentation: Cell::new(0),
            pending_paint: Cell::new(None),
            layout: Cell::new(None),
            busy: Cell::new(false),
            confirm: RefCell::new(None),
            confirmation_host,
            monitor: RefCell::new(None),
        });
        menu.places(&places);
        let weak = Rc::downgrade(&menu);
        menu.profile.set_create_popup_func(move |button| {
            if button.popover().is_none()
                && let Some(menu) = weak.upgrade()
            {
                menu.build_profile_popup();
            }
        });
        owner.replace(Rc::downgrade(&menu));
        let weak = Rc::downgrade(&menu);
        menu.browse.connect_clicked(move |_| {
            if let Some(menu) = weak.upgrade() {
                menu.show_all(!menu.all.get());
                menu.rebuild();
                menu.focus_launcher();
            }
        });
        let weak = Rc::downgrade(&menu);
        menu.view.connect_activate(move |_, position| {
            if let Some(menu) = weak.upgrade() {
                if menu.dragging.get() {
                    return;
                }
                menu.selection.set_selected(position);
                if let Some(search) = menu.search() {
                    search.selection_explicit.set(true);
                }
                menu.launch_selected();
            }
        });
        for (button, (label, _, action)) in power_buttons.iter().zip(actions) {
            let weak = Rc::downgrade(&menu);
            button.connect_clicked(move |_| {
                if let Some(menu) = weak.upgrade() {
                    if action == "Suspend" {
                        menu.session_action(action);
                    } else {
                        menu.confirm_action(label, action);
                    }
                }
            });
            Self::capability(&menu, button, label, action);
        }
        menu.wire();

        menu
    }
    fn build_profile_popup(&self) {
        let popup = gtk::Popover::builder().has_arrow(false).build();
        popup.add_css_class("launcher-popover");
        let actions = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let settings = shortcut(
            mark("User Settings"),
            "uflinux-menu-preferences-system-symbolic",
        );
        let lock = shortcut(mark("Lock"), "uflinux-menu-system-lock-screen-symbolic");
        let logout = shortcut(mark("Log out"), "uflinux-menu-system-log-out-symbolic");
        if std::env::var_os("UFLINUX_RDS_MODE").is_some() {
            lock.set_sensitive(false);
            lock.set_tooltip_text(Some(&tr("Log out to end this remote session")));
        }
        actions.append(&settings);
        actions.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        actions.append(&lock);
        actions.append(&logout);
        popup.set_child(Some(&actions));
        let weak = self.me.clone();
        settings.connect_clicked(move |_| {
            if let Some(menu) = weak.upgrade() {
                menu.profile.popdown();
                menu.settings("users");
            }
        });
        let weak = self.me.clone();
        lock.connect_clicked(move |_| {
            if let Some(menu) = weak.upgrade() {
                menu.profile.popdown();
                menu.session_action("Lock");
            }
        });
        let weak = self.me.clone();
        logout.connect_clicked(move |_| {
            if let Some(menu) = weak.upgrade() {
                menu.confirm_action("Log out", "Logout");
            }
        });
        let weak = self.me.clone();
        popup.connect_closed(move |_| {
            if let Some(menu) = weak.upgrade()
                && menu.profile.is_mapped()
                && menu.confirm.borrow().is_none()
            {
                menu.profile.grab_focus();
            }
        });
        popup.set_offset(0, 4);
        self.profile.set_popover(Some(&popup));
    }

    pub fn is_search(&self) -> bool {
        self.dedicated.get()
    }
    fn search(&self) -> Option<Rc<SearchUi>> {
        self.search.borrow().clone()
    }

    fn mount_search(&self) {
        let dedicated = self.is_search();
        let entry = gtk::SearchEntry::builder().hexpand(true).build();
        entry.set_width_chars(6);
        entry.set_max_width_chars(if dedicated { 16 } else { 24 });
        entry.update_property(&[gtk::accessible::Property::Label(&tr(
            "Search applications and files",
        ))]);
        let status = widgets::description(NO_TEXT);
        status.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        status.set_visible(false);
        let retry = gtk::Button::with_label(&tr("Try again"));
        retry.add_css_class("pill");
        retry.set_halign(gtk::Align::Center);
        retry.set_visible(false);
        // Keep only the presentation widgets for the launcher's bounded
        // lifetime. Each opening has a fresh provider, query and selection.
        let controls = dedicated.then(|| {
            self.search_controls
                .get_or_init(|| Rc::new(DedicatedSearch::new(self)))
                .clone()
        });
        let search = Rc::new(SearchUi {
            entry,
            status,
            retry,
            dedicated: controls,
            indexed: Rc::new(Search::default()),
            available: Cell::new(true),
            selection_explicit: Cell::new(false),
            probe: RefCell::new(None),
            details_handler: Cell::new(None),
        });
        self.search.replace(Some(search.clone()));
        self.left
            .insert_child_after(&search.status, Some(&self.error));
        self.left
            .insert_child_after(&search.retry, Some(&search.status));
        self.left.append(&search.entry);

        let file_group = |object: &glib::Object| {
            matches!(
                &*object
                    .downcast_ref::<glib::BoxedAnyObject>()
                    .unwrap()
                    .borrow::<Row>(),
                Row::File(_)
            )
        };
        let grouped = gtk::SortListModel::new(Some(self.store.clone()), None::<gtk::Sorter>);
        let sections = gtk::CustomSorter::new(move |left, right| {
            file_group(left).cmp(&file_group(right)).into()
        });
        grouped.set_section_sorter(Some(&sections));
        self.selection.set_model(Some(&grouped));
        let headings = gtk::SignalListItemFactory::new();
        headings.connect_setup(|_, object| {
            let header = object.downcast_ref::<gtk::ListHeader>().unwrap();
            let label = gtk::Label::new(Some(&tr("Files and folders")));
            label.set_xalign(0.0);
            label.add_css_class("heading");
            label.add_css_class("start-heading");
            header.set_child(Some(&label));
        });
        headings.connect_bind(move |_, object| {
            let header = object.downcast_ref::<gtk::ListHeader>().unwrap();
            if let Some(label) = header.child() {
                label.set_visible(header.item().as_ref().is_some_and(file_group));
            }
        });
        self.view.set_header_factory(Some(&headings));
        self.view
            .update_property(&[gtk::accessible::Property::Label(&tr(
                "Applications and files",
            ))]);

        let weak = self.me.clone();
        let source = Rc::downgrade(&search);
        search.indexed.on_changed(move || {
            if let (Some(menu), Some(search)) = (weak.upgrade(), source.upgrade()) {
                if search.indexed.failed() {
                    menu.provider_state(&search, false);
                }
                menu.rebuild();
            }
        });
        let weak = self.me.clone();
        let source = Rc::downgrade(&search);
        search.entry.connect_changed(move |_| {
            if let (Some(menu), Some(search)) = (weak.upgrade(), source.upgrade()) {
                menu.failure("");
                search.selection_explicit.set(false);
                menu.query(&search);
                menu.rebuild();
                if menu.store.n_items() != 0 {
                    menu.selection.set_selected(0);
                }
            }
        });
        let weak = self.me.clone();
        search.entry.connect_activate(move |_| {
            if let Some(menu) = weak.upgrade() {
                menu.launch_selected();
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = self.me.clone();
        let source = Rc::downgrade(&search);
        keys.connect_key_pressed(move |_, key, _, _| {
            if matches!(key, gtk::gdk::Key::Down | gtk::gdk::Key::Up)
                && let (Some(menu), Some(search)) = (weak.upgrade(), source.upgrade())
                && menu.store.n_items() > 0
            {
                let current = menu.selection.selected().min(menu.store.n_items() - 1);
                search.selection_explicit.set(true);
                menu.selection.set_selected(current);
                menu.view.grab_focus();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        search.entry.add_controller(keys);
        let weak = self.me.clone();
        search.retry.connect_clicked(move |_| {
            if let Some(menu) = weak.upgrade() {
                menu.check_provider();
            }
        });
        if let Some(controls) = &search.dedicated {
            self.left.prepend(&controls.header);
            self.card.append(&controls.details);
            let weak = self.me.clone();
            search
                .details_handler
                .set(Some(self.selection.connect_selected_item_notify(
                    move |_| {
                        if let Some(menu) = weak.upgrade() {
                            menu.show_details();
                        }
                    },
                )));
        }
        self.update_search_preferences(&search);
        self.show_details();
    }

    fn unmount_search(&self) -> bool {
        let Some(search) = self.search.take() else {
            return false;
        };
        if let Some(probe) = search.probe.take() {
            probe.abort();
        }
        search.indexed.stop();
        if let Some(handler) = search.details_handler.take() {
            self.selection.disconnect(handler);
        }
        self.view.set_header_factory(None::<&gtk::ListItemFactory>);
        self.selection.set_model(Some(&self.store));
        self.view
            .update_property(&[gtk::accessible::Property::Label(&tr("Applications"))]);
        if search.entry.parent().as_ref() == Some(self.root.upcast_ref()) {
            self.root.remove_overlay(&search.entry);
        } else {
            self.left.remove(&search.entry);
        }
        self.left.remove(&search.status);
        self.left.remove(&search.retry);
        if let Some(controls) = &search.dedicated {
            controls.more.popdown();
            controls.stack.set_visible_child_name("all");
            controls.filters.set_sensitive(true);
            controls.image.clear();
            for label in [&controls.name, &controls.description] {
                label.set_text("");
                label.set_tooltip_text(None);
            }
            self.left.remove(&controls.header);
            self.card.remove(&controls.details);
        }
        true
    }

    fn focus_launcher(&self) {
        if let Some(search) = self.search() {
            if search.available.get() {
                search.entry.grab_focus();
            } else {
                search.retry.grab_focus();
            }
        } else if self.all.get() {
            self.view.grab_focus();
        } else {
            self.browse.grab_focus();
        }
    }

    pub fn preferences(&self, prefs: &settings_core::desktop::Desktop) {
        if *self.prefs.borrow() == *prefs {
            return;
        }
        self.prefs.replace(prefs.clone());
        let mut focus_changed = false;
        if !self.is_search() && !prefs.start_menu_search {
            focus_changed = self.search().is_some_and(|search| {
                gtk::prelude::RootExt::focus(&self.window).is_some_and(|focus| {
                    focus.is_ancestor(&search.entry)
                        || focus == search.entry.clone().upcast::<gtk::Widget>()
                        || focus == search.retry.clone().upcast::<gtk::Widget>()
                })
            });
            self.unmount_search();
        } else if let Some(search) = self.search() {
            self.update_search_preferences(&search);
        } else if self.window.is_visible() && !self.dragging.get() {
            self.mount_search();
            self.check_provider();
            focus_changed = true;
        }
        self.rebuild();
        self.layout(self.window.width(), self.window.height());
        if focus_changed && self.confirm.borrow().is_none() {
            self.focus_launcher();
        }
    }

    fn update_search_preferences(&self, search: &SearchUi) {
        let files = self.prefs.borrow().files;
        if let Some(dedicated) = &search.dedicated {
            self.layout.take();
            dedicated.set_files(files);
            search.entry.set_placeholder_text(Some(&tr(if files {
                "Search apps and files"
            } else {
                "Search apps"
            })));
        } else {
            search.entry.set_placeholder_text(Some(&tr(if files {
                mark("Search applications and files…")
            } else {
                mark("Search applications…")
            })));
        }
        self.query(search);
    }

    fn query(&self, search: &SearchUi) {
        if !search.available.get() {
            return;
        }
        let prefs = self.prefs.borrow();
        let scope = search.scope();
        search.indexed.set_text(
            &search.entry.text(),
            crate::start_search::Options {
                apps: scope.as_deref() != Some("files"),
                files: prefs.files && scope.as_deref() != Some("apps"),
                content: prefs.content,
                hidden: prefs.hidden,
            },
        );
    }

    pub fn set_mode(&self, dedicated: bool) {
        if self.dedicated.replace(dedicated) == dedicated {
            return;
        }
        self.profile.popdown();
        self.dismiss_confirmation();
        self.unmount_search();
        self.show_all(false);
        self.failure("");
        self.card.set_homogeneous(dedicated);
        self.window.set_title(Some(&if dedicated {
            tr("Search")
        } else {
            tr("Start menu")
        }));
        self.right.set_visible(!dedicated);
        self.browse.set_visible(!dedicated);
        if !dedicated && !self.prefs.borrow().start_menu_search {
            self.rebuild();
        }
    }

    fn show_all(&self, all: bool) -> bool {
        if self.all.replace(all) == all {
            return false;
        }
        let text = tr(if all {
            mark("Back to favorites")
        } else {
            mark("All Applications")
        });
        self.browse.set_tooltip_text(Some(&text));
        self.browse
            .update_property(&[gtk::accessible::Property::Label(&text)]);
        if let Some(label) = self
            .browse
            .child()
            .and_then(|row| row.last_child())
            .and_downcast::<gtk::Label>()
        {
            label.set_text(&text);
        }
        true
    }

    fn selected_row(&self) -> Option<Row> {
        let object = self
            .selection
            .selected_item()
            .and_downcast::<glib::BoxedAnyObject>()?;
        Some(object.borrow::<Row>().clone())
    }

    fn show_details(&self) {
        let Some(search) = self.search() else { return };
        let Some(ui) = &search.dedicated else { return };
        let selection = self.selected_row();
        ui.more.set_sensitive(selection.is_some());
        ui.details
            .set_visible(!ui.more.get_visible() && selection.is_some());
        let Some(row) = selection else {
            ui.more.popdown();
            ui.image.clear();
            return;
        };
        let (name, description, new_window, pinned, folder) = match &row {
            Row::App(app) => {
                let pinned = self
                    .app
                    .upgrade()
                    .and_then(|a| a.panel.borrow().as_ref().map(|p| p.pinned(&app.id)));
                (&app.name, &app.description, app.new_window, pinned, false)
            }
            Row::File(hit) => (
                &hit.name,
                &hit.path,
                false,
                None,
                Path::new(&hit.path).parent().is_some(),
            ),
        };
        ui.new_window.set_visible(new_window);
        ui.pin.set_visible(pinned == Some(false));
        ui.unpin.set_visible(pinned == Some(true));
        ui.folder.set_visible(folder);
        if ui.details.get_visible() {
            row_icon(&ui.image, &row);
            ui.name.set_text(name);
            ui.name.set_tooltip_text(Some(name));
            ui.description.set_text(description);
            ui.description.set_tooltip_text(Some(description));
            ui.description.set_visible(!description.is_empty());
        }
    }
    pub fn matches_output(&self, output: &str) -> bool {
        output.is_empty()
            || *self.output.borrow() == output
            || self
                .monitor
                .borrow()
                .as_ref()
                .is_some_and(|(monitor, _)| monitor.connector().as_deref() == Some(output))
    }
    pub fn set_output(self: &Rc<Self>, output: &str) {
        if *self.output.borrow() != output {
            self.hide();
            self.output.replace(output.to_string());
        }
        if gtk4_layer_shell::is_supported() {
            let display = gtk::prelude::WidgetExt::display(&self.window);
            let monitor = display
                .monitors()
                .iter::<gtk::gdk::Monitor>()
                .flatten()
                .find(|monitor| monitor.connector().as_deref() == Some(output));
            self.window.set_monitor(monitor.as_ref());
            if let Some(monitor) = monitor {
                self.track_monitor(&monitor);
            }
        }
    }
    fn escape(&self) {
        if self.profile.is_active() {
            self.profile.popdown();
            return;
        }
        if self.is_search() {
            if let Some(search) = self.search()
                && let Some(ui) = &search.dedicated
                && ui.more.is_active()
            {
                ui.more.popdown();
                return;
            }
            self.hide();
            return;
        }
        let confirming = self.confirm.borrow().is_some();
        if confirming {
            self.dismiss_confirmation();
            self.focus_launcher();
        } else if let Some(search) = self
            .search()
            .filter(|search| !search.entry.text().is_empty())
        {
            search.entry.set_text("");
        } else if self.show_all(false) {
            self.rebuild();
            self.focus_launcher();
        } else {
            self.hide();
        }
    }

    fn type_to_search(
        &self,
        controller: &gtk::EventControllerKey,
        key: gtk::gdk::Key,
        modifiers: gtk::gdk::ModifierType,
    ) -> bool {
        use gtk::gdk::ModifierType as Modifiers;

        if self.is_search()
            || self.prefs.borrow().start_menu_search
            || !self.window.is_visible()
            || self.dragging.get()
            || self.busy.get()
            || self.profile.is_active()
            || self.confirm.borrow().is_some()
            || modifiers
                .intersects(Modifiers::SUPER_MASK | Modifiers::META_MASK | Modifiers::HYPER_MASK)
        {
            return false;
        }
        let consumed = controller
            .current_event()
            .and_then(|event| event.downcast::<gtk::gdk::KeyEvent>().ok())
            .map_or_else(Modifiers::empty, |event| event.consumed_modifiers());
        if (modifiers - consumed).intersects(Modifiers::CONTROL_MASK | Modifiers::ALT_MASK) {
            return false;
        }
        let character = key
            .to_unicode()
            .filter(|ch| !ch.is_whitespace() && !ch.is_control());
        let composing = key == gtk::gdk::Key::Multi_key
            || (character.is_none() && key.name().is_some_and(|name| name.starts_with("dead_")));
        if character.is_none() && !composing {
            return false;
        }
        let Some(app) = self.app.upgrade() else {
            return false;
        };
        let output = self.output.borrow().clone();
        app.open_menu(&output, true);
        let Some(search) = self.search() else {
            return false;
        };
        // The editable only exists after the handoff, so its interceptor cannot
        // catch this event. Forward it to GtkText to preserve compose state.
        #[allow(deprecated)]
        let handled = search
            .entry
            .delegate()
            .and_downcast::<gtk::Text>()
            .is_some_and(|editable| controller.forward(&editable));
        if !handled && let Some(ch) = character {
            let mut utf8 = [0; 4];
            search.entry.set_text(ch.encode_utf8(&mut utf8));
            search.entry.set_position(-1);
        }
        true
    }

    fn dismiss_confirmation(&self) {
        let previous = self.confirm.borrow_mut().take();
        self.confirmation_host.set_visible(false);
        if let Some(panel) = previous {
            panel.set_visible(false);
            let host = self.confirmation_host.clone();
            // Release the event target after GTK finishes dispatching it.
            glib::idle_add_local_once(move || {
                if panel.parent().is_some() {
                    host.remove(&panel);
                }
            });
        }
    }
    pub fn defer_hide(self: &Rc<Self>) {
        if self.dragging.get() || !self.window.is_visible() {
            return;
        }
        let generation = self.presentation.get();
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(menu) = weak
                .upgrade()
                .filter(|m| m.presentation.get() == generation)
            {
                menu.hide();
            }
        });
    }

    pub fn hide(&self) {
        if self.dragging.get() || !self.window.is_visible() {
            return;
        }
        self.finish_hide();
    }
    fn finish_hide(&self) {
        self.presentation
            .set(self.presentation.get().wrapping_add(1));
        self.card.set_opacity(1.);
        self.profile.popdown();
        self.window.set_visible(false);
        if gtk4_layer_shell::is_supported() {
            self.window.set_keyboard_mode(KeyboardMode::None);
        }
        self.dismiss_confirmation();
        let all = self.show_all(false);
        let had_search = self.unmount_search();
        self.failure("");
        if had_search || all {
            self.rebuild();
        }
        if self.store.n_items() > 0 {
            self.selection.set_selected(0);
        }
        if let Some(app) = self.app.upgrade() {
            app.report_status();
        }
    }
    pub fn shutdown(&self) {
        self.cleanup();
        self.window.destroy();
    }
    fn provider_state(&self, search: &SearchUi, available: bool) {
        search.available.set(available);
        search.retry.set_visible(!available);
        if !available {
            search.retry.grab_focus();
        }
        search.entry.set_sensitive(available);
        if let Some(dedicated) = &search.dedicated {
            dedicated.filters.set_sensitive(available);
        }
        if !available {
            // Cancel both requests. Retain the entry text to retry the same query.
            search.indexed.set_text("", Default::default());
        }
    }

    fn check_provider(&self) {
        let Some(search) = self.search() else { return };
        if let Some(probe) = search.probe.take() {
            probe.abort();
        }
        let weak = self.me.clone();
        let source = Rc::downgrade(&search);
        let indexed = search.indexed.clone();
        let dedicated = self.is_search();
        let probe = glib::spawn_future_local(async move {
            let available = indexed.available(dedicated).await;
            if let (Some(menu), Some(search)) = (weak.upgrade(), source.upgrade())
                && menu.window.is_visible()
            {
                let was_disabled = !search.available.get();
                menu.provider_state(&search, available);
                if available && was_disabled {
                    menu.query(&search);
                    search.entry.grab_focus();
                }
                if !available || was_disabled {
                    menu.rebuild();
                }
            }
        });
        search.probe.replace(Some(probe));
    }

    pub fn present(self: &Rc<Self>) {
        self.presentation
            .set(self.presentation.get().wrapping_add(1));
        if self.is_search() || self.prefs.borrow().start_menu_search {
            if self.search().is_none() {
                self.mount_search();
                self.rebuild();
            }
            self.check_provider();
        }
        let began = self
            .app
            .upgrade()
            .map(|app| app.frame_start())
            .unwrap_or_else(Instant::now);
        if gtk4_layer_shell::is_supported() {
            self.window.set_keyboard_mode(KeyboardMode::Exclusive);
        }
        let opening = !self.window.is_visible();
        self.window.present();
        if opening {
            self.fade.play(&self.card, self.prefs.borrow().popups);
        }
        if let Some(app) = self.app.upgrade() {
            app.report_status();
        }
        self.layout(self.window.width(), self.window.height());
        self.focus_launcher();
        if std::env::var_os("UFLINUX_SETTINGS_BENCH").is_some() {
            self.pending_paint.set(Some(began));
        }
    }
    fn wire(self: &Rc<Self>) {
        crate::popup::manage_popup_surface(&self.window);
        let weak = self.me.clone();
        self.window.connect_unmap(move |_| {
            if let Some(menu) = weak.upgrade() {
                menu.layout.take();
                menu.pending_paint.take();
            }
        });
        // Observe frames that GTK paints anyway. A rapid hide must not leave
        // a tick callback waiting for the next presentation's catalog.
        if std::env::var_os("UFLINUX_SETTINGS_BENCH").is_some() {
            let weak = self.me.clone();
            self.window.connect_realize(move |window| {
                if let Some(clock) = window.frame_clock() {
                    let weak = weak.clone();
                    clock.connect_after_paint(move |_| {
                        if let Some(menu) = weak.upgrade()
                            && menu.loaded.get()
                            && let Some(began) = menu.pending_paint.take()
                        {
                            eprintln!(
                                "UFLINUX_START_MENU_FIRST_FRAME_MS={:.1}",
                                began.elapsed().as_secs_f64() * 1000.0
                            );
                            eprintln!("UFLINUX_START_PAINT_US={}", glib::monotonic_time());
                        }
                    });
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.window.connect_realize(move |window| {
            // Cairo has no shadow fast path: the card's box-shadow costs a
            // full-output surface allocation, so opt out when software-rendering.
            if window
                .renderer()
                .is_some_and(|renderer| renderer.is::<gtk::gsk::CairoRenderer>())
            {
                window.add_css_class("software-renderer");
            }
            if let Some(surface) = window.surface() {
                let target = weak.clone();
                surface.connect_layout(move |_, w, h| {
                    if let Some(menu) = target.upgrade() {
                        menu.layout(w, h);
                    }
                });
                let target = weak.clone();
                surface.connect_enter_monitor(move |_, monitor| {
                    if let Some(menu) = target.upgrade() {
                        menu.track_monitor(monitor);
                    }
                });
            }
        });
        let weak = Rc::downgrade(self);
        self.window.connect_map(move |window| {
            if let Some(menu) = weak.upgrade() {
                menu.layout(window.width(), window.height());
                menu.focus_launcher();
                if let Some(monitor) = gtk4_layer_shell::is_supported()
                    .then(|| window.monitor())
                    .flatten()
                {
                    menu.track_monitor(&monitor);
                }
            }
        });
        let gesture = gtk::GestureClick::new();
        gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        gesture.connect_pressed(move |gesture, _, x, y| {
            if let Some(menu) = weak.upgrade() {
                let point = gtk::graphene::Point::new(x as f32, y as f32);
                if (menu.is_search()
                    && menu.search().is_some_and(|search| {
                        search
                            .entry
                            .compute_bounds(&menu.root)
                            .is_some_and(|r| r.contains_point(&point))
                    }))
                    || menu
                        .card
                        .compute_bounds(&menu.root)
                        .is_some_and(|r| r.contains_point(&point))
                {
                    gesture.set_state(gtk::EventSequenceState::Denied);
                } else {
                    // Keep the surface mapped through release so the panel button
                    // beneath it cannot receive the second half of the click.
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                }
            }
        });
        let weak = Rc::downgrade(self);
        gesture.connect_released(move |gesture, _, _, _| {
            if gesture.current_sequence().is_none()
                || gesture.handles_sequence(gesture.current_sequence().as_ref())
            {
                if let Some(menu) = weak.upgrade() {
                    menu.hide();
                }
            }
        });
        self.root.add_controller(gesture);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |controller, key, _, modifiers| {
            let Some(menu) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if key == gtk::gdk::Key::Escape {
                menu.escape();
                return glib::Propagation::Stop;
            }
            menu.type_to_search(controller, key, modifiers).into()
        });
        self.window.add_controller(keys);
        let seen = Rc::new(Cell::new(false));
        let weak = Rc::downgrade(self);
        self.window.connect_is_active_notify(move |window| {
            if window.is_active() {
                seen.set(true);
            } else if seen.get() {
                let weak = weak.clone();
                glib::idle_add_local_once(move || {
                    if let Some(menu) = weak.upgrade() {
                        let owned_modal = menu.app.upgrade().is_some_and(|app| {
                            app.application
                                .windows()
                                .iter()
                                .any(|w| w.is_visible() && w.is_modal())
                        });
                        if !menu.closed.get()
                            && !menu.busy.get()
                            && !menu.window.is_active()
                            && !owned_modal
                        {
                            menu.hide();
                        }
                    }
                });
            }
        });
        let weak = Rc::downgrade(self);
        self.window.connect_close_request(move |_| {
            if let Some(menu) = weak.upgrade() {
                menu.hide();
            }
            glib::Propagation::Stop
        });
    }
    fn place_entry(&self, entry: &gtk::SearchEntry, overlay: bool, offset: i32, column_width: i32) {
        let moved = entry.parent().as_ref() == Some(self.root.upcast_ref()) && !overlay
            || entry.parent().as_ref() == Some(self.left.upcast_ref()) && overlay;
        if moved {
            if overlay {
                self.left.remove(entry);
                entry.set_valign(gtk::Align::End);
                entry.add_css_class("taskbar-entry");
                self.root.add_overlay(entry);
            } else {
                self.root.remove_overlay(entry);
                entry.set_valign(gtk::Align::Fill);
                entry.remove_css_class("taskbar-entry");
                self.left.append(entry);
            }
        }
        entry.set_margin_start(if overlay { offset } else { 0 });
        entry.set_margin_bottom(if overlay {
            (BAR_HEIGHT - SEARCH_HEIGHT) / 2
        } else {
            0
        });
        entry.set_width_request(if overlay { SEARCH_WIDTH } else { column_width });
        entry.set_halign(if overlay || column_width > 0 {
            gtk::Align::Start
        } else {
            gtk::Align::Fill
        });
        if moved && self.window.is_visible() {
            entry.grab_focus();
        }
    }
    pub fn monitor_connector(&self) -> Option<glib::GString> {
        self.monitor
            .borrow()
            .as_ref()
            .and_then(|(monitor, _)| monitor.connector())
    }
    fn search_offset(&self) -> i32 {
        let output = self.output.borrow();
        let active_monitor = self.monitor_connector();
        let output = if output.is_empty() {
            active_monitor.as_deref().unwrap_or_default()
        } else {
            output.as_str()
        };
        self.app
            .upgrade()
            .and_then(|a| {
                a.panel
                    .borrow()
                    .as_ref()
                    .and_then(|p| p.search_offset(output))
            })
            .unwrap_or(PANEL_BUTTON_WIDTH)
    }
    fn layout(&self, width: i32, height: i32) {
        if self.dragging.get() || width < 1 || height < 1 || self.closed.get() {
            return;
        }
        let dedicated = self.is_search();
        let wide = dedicated && width >= 660 && height >= 445;
        let overlay = dedicated && self.prefs.borrow().search == 0 && width >= SEARCH_BOX_MIN_WIDTH;
        // Map, present and the surface layout signal can all deliver the same
        // allocation. Reapply on remap or when the search entry changes.
        let layout = Layout {
            width,
            height,
            dedicated,
            search_offset: overlay.then(|| self.search_offset()),
        };
        if self.layout.replace(Some(layout)) == Some(layout) {
            return;
        }
        let search_offset = layout.search_offset.unwrap_or(8);
        let offset = search_offset.min((width - SEARCH_WIDTH).max(0));
        self.card.set_margin_start(search_offset);
        let (max_width, max_height) = if dedicated {
            (if wide { 680 } else { 520 }, 480)
        } else {
            (480, 560)
        };
        let card_width = (width - search_offset - 8).clamp(200, max_width);
        if height < 510 {
            self.right.add_css_class("compact");
        } else {
            self.right.remove_css_class("compact");
        }
        self.card.set_size_request(
            card_width,
            (height - crate::popup::PANEL_INSET - 16).clamp(160, max_height),
        );
        if let Some(search) = self.search()
            && let Some(controls) = &search.dedicated
        {
            // Keep the filters and entry stationary when an empty state spans
            // both columns. The card has two 12px insets and a 12px gutter.
            let column_width = if wide { (card_width - 36) / 2 } else { -1 };
            let align = if wide {
                gtk::Align::Start
            } else {
                gtk::Align::Fill
            };
            controls.header.set_halign(align);
            controls.header.set_width_request(column_width);
            if controls.more.get_visible() == wide {
                controls.set_wide(wide);
                self.show_details();
            }
            controls.fit_filters(if wide { column_width } else { card_width - 24 });
            self.place_entry(&search.entry, overlay, offset, column_width);
        }
        if let Some(surface) = self.window.surface() {
            crate::popup::set_input_region(
                &surface,
                width,
                height,
                if overlay {
                    // Only the entry overlays the panel. Start stays clickable.
                    Some((offset, SEARCH_WIDTH))
                } else if dedicated {
                    None
                } else {
                    Some((0, PANEL_BUTTON_WIDTH))
                },
            );
        }
    }
    fn track_monitor(self: &Rc<Self>, monitor: &gtk::gdk::Monitor) {
        if self
            .monitor
            .borrow()
            .as_ref()
            .is_some_and(|(m, _)| m == monitor)
        {
            return;
        }
        if let Some((old, id)) = self.monitor.borrow_mut().take() {
            old.disconnect(id);
        }
        let weak = Rc::downgrade(self);
        let id = monitor.connect_invalidate(move |_| {
            if let Some(menu) = weak.upgrade() {
                menu.hide();
            }
        });
        self.monitor.replace(Some((monitor.clone(), id)));
        // A keyboard shortcut can omit the output until the compositor
        // places the popup. Update the active taskbar button on arrival.
        if self.output.borrow().is_empty()
            && self.window.is_visible()
            && let Some(app) = self.app.upgrade()
        {
            app.report_status();
        }
    }
    fn cleanup(&self) {
        if self.closed.replace(true) {
            return;
        }
        self.unmount_search();
        if let Some((monitor, id)) = self.monitor.borrow_mut().take() {
            monitor.disconnect(id);
        }
        self.dismiss_confirmation();
        self.store.remove_all();
        self.catalog.take();
    }
    pub fn set_catalog(&self, data: Rc<Catalog>) {
        self.catalog.replace(data);
        self.loaded.set(true);
        self.rebuild();
    }
    pub fn can_release(&self) -> bool {
        !self.window.is_visible()
            && !self.busy.get()
            && !self.dragging.get()
            && self.confirm.borrow().is_none()
    }
    fn rebuild(&self) {
        let search = self.search();
        let query = search.as_ref().map(|search| search.entry.text());
        let searching = query.as_ref().is_some_and(|q| !q.trim().is_empty());
        let scope = search.as_ref().and_then(|search| search.scope());
        let all = self.all.get() || scope.as_deref() == Some("apps");
        let files_only = scope.as_deref() == Some("files");
        let data = self.catalog.borrow();
        let mut rows = Vec::new();
        let mut status = "";
        if let Some(search) = search.as_ref().filter(|_| searching) {
            search.indexed.results(|apps, files| {
                for hit in &apps.hits {
                    if let Some(entry) = data.find_path(Path::new(&hit.path)) {
                        rows.push(Row::App(entry.clone()));
                    }
                }
                if !apps.unavailable && !apps.pending {
                    rows.extend(files.hits.iter().cloned().map(Row::File));
                }
                status = if apps.pending || files.pending {
                    mark("Searching…")
                } else if files.unavailable {
                    mark("File search unavailable")
                } else {
                    ""
                };
            });
        } else {
            let entries = if files_only {
                status = mark("Type to search files and folders");
                &[][..]
            } else if all {
                &data.entries
            } else {
                &data.favorites
            };
            rows.extend(entries.iter().cloned().map(Row::App));
        }
        if let Some(search) = &search {
            if !search.available.get() {
                status = mark("Search unavailable. Check UFlinux Files and try again.");
            }
            search
                .status
                .set_visible(!rows.is_empty() && !status.is_empty());
            if !status.is_empty() {
                search.status.set_text(&tr(status));
            }
        }
        self.heading.set_text(&tr(if !self.loaded.get() {
            mark("Loading applications…")
        } else if searching {
            mark("Search results")
        } else if all {
            mark("All Applications")
        } else {
            "Favorites"
        }));
        // File hits often arrive after the apps. Keep unchanged rows bound
        // so their icons, accessibility objects and selection survive.
        let old_len = self.store.n_items() as usize;
        let new_len = rows.len();
        let matches = |old: usize, new: usize| {
            self.store
                .item(old as u32)
                .and_downcast::<glib::BoxedAnyObject>()
                .is_some_and(|object| *object.borrow::<Row>() == rows[new])
        };
        let common = old_len.min(new_len);
        let prefix = (0..common).take_while(|&i| matches(i, i)).count();
        if prefix != old_len || prefix != new_len {
            let suffix = (1..=common - prefix)
                .take_while(|&i| matches(old_len - i, new_len - i))
                .count();
            let selected = self
                .selection
                .selected_item()
                .and_downcast::<glib::BoxedAnyObject>()
                .and_then(|object| rows.iter().position(|row| *object.borrow::<Row>() == *row));
            let objects: Vec<_> = rows
                .drain(prefix..new_len - suffix)
                .map(glib::BoxedAnyObject::new)
                .collect();
            self.store
                .splice(prefix as u32, (old_len - prefix - suffix) as u32, &objects);
            if new_len > 0 {
                let preserve = !searching
                    || search
                        .as_ref()
                        .is_some_and(|search| search.selection_explicit.get());
                self.selection.set_selected(if preserve {
                    selected.unwrap_or(0) as u32
                } else {
                    0
                });
            }
        }
        let empty = self.loaded.get() && self.store.n_items() == 0;
        // File rows already have a "Files and folders" section heading.
        self.heading.set_visible(!empty && !files_only);
        self.scroll.set_visible(!empty);
        if empty {
            let page = self.empty.get_or_init(|| {
                let page = adw::StatusPage::builder()
                    .css_classes(["compact"])
                    .vexpand(true)
                    .build();
                self.left.insert_child_after(&page, Some(&self.heading));
                page
            });
            page.set_icon_name(Some(if searching || !status.is_empty() {
                "system-search-symbolic"
            } else {
                "view-app-grid-symbolic"
            }));
            page.set_title(&tr(if !status.is_empty() {
                status
            } else if searching {
                mark("No matching results")
            } else {
                mark("No applications available")
            }));
            page.set_visible(true);
        } else if let Some(page) = self.empty.get() {
            page.set_visible(false);
        }
    }
    pub fn failure(&self, message: &str) {
        // The service answers in English and every caller hands on its own words,
        // so the strip the user reads goes through the catalogue here.
        let message = tr(message);
        self.error
            .set_tooltip_text((!message.is_empty()).then_some(message.as_str()));
        self.error.set_text(&message);
        self.error.set_visible(!message.is_empty());
    }
    fn settings(self: &Rc<Self>, page: &str) {
        if let Some(app) = self.app.upgrade() {
            app.open_page(page);
        }
    }
    fn launch_selected(self: &Rc<Self>) {
        if self.busy.get() {
            return;
        }
        let Some(object) = self
            .selection
            .selected_item()
            .and_downcast::<glib::BoxedAnyObject>()
        else {
            return;
        };
        enum Launch {
            App(gio_unix::DesktopAppInfo),
            File(glib::GString),
        }
        let (launch, failure) = match &*object.borrow::<Row>() {
            Row::App(entry) => {
                if entry.id == "org.uflinux.Settings.desktop"
                    && !settings_core::graphics::load()
                        .contains_key("native:org.uflinux.Settings.desktop")
                {
                    self.settings("network");
                    return;
                }
                let Some(info) =
                    gio_unix::DesktopAppInfo::new(&entry.id).filter(|app| app.should_show())
                else {
                    self.failure(&tr("This application is no longer available"));
                    if let Some(app) = self.app.upgrade() {
                        app.reload_catalog();
                    }
                    return;
                };
                let info = crate::graphics::prepare(info);
                if entry.id == catalog::TERMINAL
                    && self
                        .search()
                        .is_none_or(|search| search.entry.text().is_empty())
                    && !self.all.get()
                    && info.list_actions().iter().any(|a| a == "new-window")
                {
                    let context = crate::graphics::launch_context(
                        &gtk::prelude::WidgetExt::display(&self.window),
                    );
                    info.launch_action("new-window", Some(&context));
                    self.hide();
                    return;
                }
                (Launch::App(info), "Could not launch application")
            }
            Row::File(_)
                if self.search().is_none_or(|search| {
                    search.indexed.apps_pending()
                        || (!self.loaded.get() && !search.selection_explicit.get())
                }) =>
            {
                return;
            }
            Row::File(hit) => (
                Launch::File(gio::File::for_path(&hit.path).uri()),
                mark("Could not open file"),
            ),
        };
        self.busy.set(true);
        self.view.set_sensitive(false);
        self.failure("");
        let context =
            crate::graphics::launch_context(&gtk::prelude::WidgetExt::display(&self.window));
        let weak = Rc::downgrade(self);
        let presentation = self.presentation.get();
        glib::MainContext::default().spawn_local(async move {
            let result = match launch {
                Launch::App(info) => info.launch_uris_future(&[], Some(&context)).await,
                Launch::File(uri) => crate::graphics::open_uri(&uri, &context).await,
            };
            if let Some(menu) = weak.upgrade() {
                menu.busy.set(false);
                menu.view.set_sensitive(true);
                if menu.presentation.get() != presentation || !menu.window.is_visible() {
                    return;
                }
                match result {
                    Ok(()) => menu.hide(),
                    Err(e) => {
                        menu.failure(&format!("{}: {}", tr(failure), e));
                        if menu.window.is_visible() {
                            menu.focus_launcher();
                        }
                    }
                }
            }
        });
    }
    fn places(self: &Rc<Self>, parent: &gtk::Box) {
        let home = glib::home_dir();
        self.place(
            parent,
            mark("Home"),
            "uflinux-menu-user-home-symbolic",
            Some(home.clone()),
        );
        for (name, icon, kind) in [
            (
                mark("Documents"),
                "uflinux-menu-folder-documents-symbolic",
                glib::UserDirectory::Documents,
            ),
            (
                mark("Downloads"),
                "uflinux-menu-folder-download-symbolic",
                glib::UserDirectory::Downloads,
            ),
            (
                mark("Music"),
                "uflinux-menu-folder-music-symbolic",
                glib::UserDirectory::Music,
            ),
            (
                mark("Pictures"),
                "uflinux-menu-folder-pictures-symbolic",
                glib::UserDirectory::Pictures,
            ),
            (
                mark("Videos"),
                "uflinux-menu-folder-videos-symbolic",
                glib::UserDirectory::Videos,
            ),
        ] {
            let path = glib::user_special_dir(kind).filter(|p| p != &home);
            self.place(parent, name, icon, path);
        }
        parent.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let settings = shortcut("Settings", "uflinux-menu-preferences-system-symbolic");
        let weak = Rc::downgrade(self);
        settings.connect_clicked(move |_| {
            if let Some(menu) = weak.upgrade() {
                menu.settings("network");
            }
        });
        parent.append(&settings);
        let terminal = shortcut("Terminal", "uflinux-menu-utilities-terminal-symbolic");
        let weak = Rc::downgrade(self);
        terminal.connect_clicked(move |_| {
            if let Some(menu) = weak.upgrade() {
                if let Some(info) = gio_unix::DesktopAppInfo::new(catalog::TERMINAL) {
                    let context = crate::graphics::launch_context(
                        &gtk::prelude::WidgetExt::display(&menu.window),
                    );
                    let info = crate::graphics::prepare(info);
                    if info.list_actions().iter().any(|a| a == "new-window") {
                        info.launch_action("new-window", Some(&context));
                    } else if let Err(error) = info.launch(&[], Some(&context)) {
                        menu.failure(&format!("{}: {error}", tr("Could not launch application")));
                        return;
                    }
                    menu.hide();
                } else {
                    menu.failure(&tr("Terminal is not installed"));
                }
            }
        });
        for (button, id) in [
            (&terminal, catalog::TERMINAL),
            (&settings, "org.uflinux.Settings.desktop"),
        ] {
            app_source(button, Rc::new(RefCell::new(self.me.clone())), move || {
                let app = gio_unix::DesktopAppInfo::new(id).filter(|a| a.should_show())?;
                Some((id.into(), app.icon()?.to_string()?.to_string()))
            });
        }
        parent.append(&terminal);
    }
    fn place(self: &Rc<Self>, parent: &gtk::Box, name: &str, icon: &str, path: Option<PathBuf>) {
        let button = shortcut(name, icon);
        if let Some(path) = path.filter(|p| p.is_dir()) {
            let uri = gio::File::for_path(path).uri();
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(menu) = weak.upgrade() {
                    let uri = uri.clone();
                    let weak = Rc::downgrade(&menu);
                    let presentation = menu.presentation.get();
                    let context = crate::graphics::launch_context(
                        &gtk::prelude::WidgetExt::display(&menu.window),
                    );
                    glib::MainContext::default().spawn_local(async move {
                        let result = crate::graphics::open_uri(&uri, &context).await;
                        if let Some(menu) = weak.upgrade() {
                            if menu.presentation.get() != presentation || !menu.window.is_visible()
                            {
                                return;
                            }
                            match result {
                                Ok(()) => menu.hide(),
                                Err(e) => {
                                    menu.failure(&format!("{}: {}", tr("Could not open folder"), e))
                                }
                            }
                        }
                    });
                }
            });
        } else {
            button.set_sensitive(false);
            button.set_tooltip_text(Some(&tr("This folder is not configured or does not exist")));
        }
        parent.append(&button);
    }
    fn capability(
        menu: &Rc<Self>,
        button: &gtk::Button,
        label: &'static str,
        action: &'static str,
    ) {
        button.set_sensitive(false);
        button.set_tooltip_text(Some(&tr("Checking whether this action is available…")));
        let target = button.downgrade();
        let weak = Rc::downgrade(menu);
        glib::MainContext::default().spawn_local(async move {
            let result = async {
                let connection = gio::bus_get_future(gio::BusType::System)
                    .await
                    .map_err(|e| e.to_string())?;
                let reply = connection
                    .call_future(
                        Some("org.freedesktop.login1"),
                        "/org/freedesktop/login1",
                        "org.freedesktop.login1.Manager",
                        &format!("Can{action}"),
                        None,
                        None,
                        gio::DBusCallFlags::NO_AUTO_START,
                        5000,
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                Ok::<_, String>(reply.get::<(String,)>().map(|v| v.0).unwrap_or_default())
            }
            .await;
            if weak.upgrade().is_some_and(|m| !m.closed.get()) {
                if let Some(button) = target.upgrade() {
                    let allowed = matches!(&result,Ok(v) if v=="yes" || v=="challenge");
                    button.set_sensitive(allowed);
                    button.set_tooltip_text(Some(&match result {
                        Ok(v) if allowed => {
                            if v == "challenge" {
                                format!("{} · {}", tr(label), tr("Authorization may be required"))
                            } else {
                                tr(label).to_string()
                            }
                        }
                        Ok(_) => tr("This action is unavailable on this system").to_string(),
                        Err(e) => format!("{}: {e}", tr("Session manager unavailable")),
                    }));
                }
            }
        });
    }
    fn confirm_action(self: &Rc<Self>, label: &'static str, action: &'static str) {
        if self.busy.get() {
            return;
        }
        self.profile.popdown();
        self.dismiss_confirmation();
        // Keep confirmation in the same native surface so keyboard focus and
        // rapid Escape events cannot get stranded in a closing Wayland popup.
        let content = widgets::column();
        content.append(&widgets::description(&format!("{}?", tr(label))));
        let buttons = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let cancel = gtk::Button::with_label(&tr("Cancel"));
        let confirm = gtk::Button::with_label(&tr(label));
        confirm.add_css_class("destructive-action");
        buttons.append(&cancel);
        buttons.append(&confirm);
        content.append(&buttons);
        let weak = Rc::downgrade(self);
        cancel.connect_clicked(move |_| {
            if let Some(menu) = weak.upgrade() {
                menu.dismiss_confirmation();
                menu.focus_launcher();
            }
        });
        let weak = Rc::downgrade(self);
        confirm.connect_clicked(move |_| {
            if let Some(menu) = weak.upgrade() {
                menu.dismiss_confirmation();
                menu.session_action(action);
            }
        });
        self.confirmation_host.append(&content);
        self.confirm.replace(Some(content));
        self.confirmation_host.set_visible(true);
        cancel.grab_focus();
    }
    fn session_action(self: &Rc<Self>, action: &'static str) {
        if self.busy.replace(true) {
            return;
        }
        self.failure("");
        if !matches!(action, "Logout" | "Lock") {
            if let Some(app) = self.app.upgrade() {
                app.ensure_agent();
            }
        }
        self.card.set_sensitive(false);
        let weak = Rc::downgrade(self);
        let presentation = self.presentation.get();
        glib::MainContext::default().spawn_local(async move {
            let result = if action == "Lock" {
                match gio::Subprocess::newv(
                    &["/usr/libexec/uflinux-lock"].map(std::ffi::OsStr::new),
                    gio::SubprocessFlags::NONE,
                ) {
                    Ok(process) => process.wait_check_future().await.map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                }
            } else if action == "Logout" {
                settings_core::power::logout().await
            } else {
                settings_core::power::session_action(action).await
            };
            if let Some(menu) = weak.upgrade() {
                menu.busy.set(false);
                menu.card.set_sensitive(true);
                if let Some(app) = menu.app.upgrade() {
                    app.release_agent();
                }
                if menu.presentation.get() != presentation || !menu.window.is_visible() {
                    return;
                }
                match result {
                    Ok(()) => menu.hide(),
                    Err(e) => {
                        menu.failure(&format!("{}: {e}", tr("Action could not be completed")));
                        if menu.window.is_visible() {
                            menu.focus_launcher();
                        }
                    }
                }
            }
        });
    }
}

const fn mark(text: &str) -> &str {
    text
}

fn app_source(
    widget: &impl IsA<gtk::Widget>,
    owner: Rc<RefCell<Weak<Menu>>>,
    item: impl Fn() -> Option<(String, String)> + 'static,
) {
    let source = gtk::DragSource::new();
    source.set_actions(gtk::gdk::DragAction::COPY);
    source.connect_prepare(move |source, _, _| {
        let (id, icon) = item()?;
        crate::app_drag::icon(source, &source.widget()?, &icon);
        crate::app_drag::content(&id)
    });
    let begin = owner.clone();
    source.connect_drag_begin(move |_, _| {
        if let Some(menu) = begin.borrow().upgrade() {
            menu.dragging.set(true);
            // GTK defers painting the drag source. Unmap the full-output
            // layer to release input immediately, then remap transparently
            // before GDK retires its Wayland surface and cancels longer drags.
            let weak = menu.me.clone();
            glib::idle_add_local_once(move || {
                if let Some(menu) = weak.upgrade().filter(|m| m.dragging.get()) {
                    if gtk4_layer_shell::is_supported() {
                        menu.window.set_keyboard_mode(KeyboardMode::None);
                    }
                    menu.window.set_visible(false);
                    menu.card.set_opacity(0.);
                    // Let the pending frame finish before remapping.
                    let weak = menu.me.clone();
                    glib::timeout_add_local_once(std::time::Duration::from_millis(80), move || {
                        if let Some(menu) = weak.upgrade().filter(|m| m.dragging.get()) {
                            menu.window.set_visible(true);
                            if let Some(surface) = menu.window.surface() {
                                surface.set_input_region(Some(&gtk::cairo::Region::create()));
                            }
                        }
                    });
                }
            });
        }
    });
    source.connect_drag_end(move |_, _, _| {
        if let Some(menu) = owner.borrow().upgrade() {
            menu.dragging.set(false);
            menu.finish_hide();
        }
    });
    widget.add_controller(source);
}
