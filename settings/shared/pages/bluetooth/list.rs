use super::*;

pub(super) struct Navigation {
    stack: glib::WeakRef<adw::NavigationView>,
    detail: gtk::Box,
    device: RefCell<Option<String>>,
    timer: RefCell<Option<glib::SourceId>>,
    reading: std::cell::Cell<bool>,
}
impl Navigation {
    pub fn new(app: &Rc<App>, parent: &gtk::Box, list: &gtk::Box) -> Rc<Self> {
        let stack = flyout::navigation(list, &tr("Bluetooth"));
        let detail = column();
        let page = adw::NavigationPage::new(&detail, &tr("Bluetooth"));
        page.set_tag(Some("detail"));
        stack.add(&page);
        parent.append(&stack);
        stack.connect_visible_page_tag_notify(|stack| {
            let Some(scroll) = stack
                .ancestor(gtk::ScrolledWindow::static_type())
                .and_downcast::<gtk::ScrolledWindow>()
            else {
                return;
            };
            if let Some(monitor) = stack
                .native()
                .and_then(|n| n.surface())
                .and_then(|s| s.display().monitor_at_surface(&s))
            {
                let detail = stack.visible_page_tag().as_deref() == Some("detail");
                scroll.set_max_content_height(flyout::panel_height(
                    monitor.geometry().height(),
                    detail,
                ));
            }
        });
        let nav = Rc::new(Self {
            stack: stack.downgrade(),
            detail,
            device: Default::default(),
            timer: Default::default(),
            reading: Default::default(),
        });
        let weak = Rc::downgrade(app);
        let n = nav.clone();
        stack.connect_map(move |_| {
            if let Some(app) = weak.upgrade() {
                n.sync_poll(&app, &app.state.borrow().bluetooth);
            }
        });
        let weak = Rc::downgrade(app);
        let target = Rc::downgrade(&nav);
        app.bind_for(Surface::Quick, &stack, move |s| {
            if let (Some(nav), Some(app)) = (target.upgrade(), weak.upgrade()) {
                nav.sync_poll(&app, &s.bluetooth);
            }
        });
        let n = nav.clone();
        stack.connect_unmap(move |_| n.stop_poll());
        let n = nav.clone();
        stack.connect_popped(move |_, _| {
            n.device.take();
            clear(&n.detail);
        });
        nav
    }

    fn sync_poll(self: &Rc<Self>, app: &Rc<App>, bt: &Bluetooth) {
        if !bt.powered
            || !bt.running
            || !bt.enabled
            || bt.blocked
            || !self.stack.upgrade().is_some_and(|s| s.is_mapped())
        {
            self.stop_poll();
        } else if self.timer.borrow().is_none() {
            self.read(app);
            let nav = Rc::downgrade(self);
            let weak = Rc::downgrade(app);
            self.timer.replace(Some(glib::timeout_add_local(
                std::time::Duration::from_secs(2),
                move || {
                    let (Some(nav), Some(app)) = (nav.upgrade(), weak.upgrade()) else {
                        return glib::ControlFlow::Break;
                    };
                    nav.read(&app);
                    glib::ControlFlow::Continue
                },
            )));
        }
    }

    fn read(self: &Rc<Self>, app: &Rc<App>) {
        if self.reading.replace(true) {
            return;
        }
        let device = self.device.borrow().clone();
        let target = Rc::downgrade(self);
        app.refresh_quick(Action::BluetoothPoll { device }, move |_| {
            if let Some(nav) = target.upgrade() {
                nav.reading.set(false);
            }
        });
    }

    fn stop_poll(&self) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
    }

    pub fn back(&self) {
        if let Some(stack) = self.stack.upgrade() {
            stack.pop();
        }
    }
    fn open(self: &Rc<Self>, app: &Rc<App>, path: &str, button: &gtk::Button) {
        let Some(stack) = self.stack.upgrade() else {
            return;
        };
        button.grab_focus();
        clear(&self.detail);
        let back = flyout::back_button();
        let header = flyout::line();
        header.add_css_class("quick-header");
        header.append(&back);
        let heading = flyout::name_label("");
        heading.add_css_class("title-3");
        header.append(&heading);
        self.detail.append(&header);
        let body = column();
        self.detail.append(&flyout::scroll(&body));
        let more = flyout::icon_button("emblem-system-symbolic", &tr("More Settings…"));
        let p = path.to_string();
        let weak = Rc::downgrade(app);
        more.connect_clicked(move |_| {
            if let Some(app) = weak.upgrade() {
                app.open_bluetooth_device(&p)
            }
        });
        header.append(&more);
        self.device.replace(Some(path.to_owned()));
        stack.push_by_tag("detail");
        back.grab_focus();
        let n = Rc::downgrade(self);
        bind_detail(
            app,
            &body,
            path,
            Surface::Quick,
            move |name| heading.set_text(name),
            move || {
                if let Some(n) = n.upgrade() {
                    n.back()
                }
            },
        );
    }
}
pub(super) fn line_label() -> gtk::Label {
    gtk::Label::builder()
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .xalign(0.)
        .hexpand(true)
        .build()
}

pub(super) struct DeviceRow {
    pub root: gtk::Widget,
    icon: gtk::Image,
    star: gtk::Image,
    label: gtk::Label,
    subtitle: gtk::Box,
    connect: gtk::Button,
    last: Option<(String, Option<String>, bool, bool, bool, Vec<BatteryPart>)>,
}
impl DeviceRow {
    pub fn new(app: &Rc<App>, path: &str, nav: Option<&Rc<Navigation>>) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        root.set_height_request(54);
        root.add_css_class("bt-device");
        let button = gtk::Button::new();
        button.add_css_class("flat");
        button.set_hexpand(true);
        let h = gtk::Box::new(
            gtk::Orientation::Horizontal,
            if nav.is_some() { 10 } else { 12 },
        );
        let icon = device_icon("", false);
        h.append(&icon);
        let labels = column();
        labels.set_spacing(3);
        let label = flyout::name_label("");
        label.add_css_class("heading");
        // A star inside the label's text is read out as “black star”, so the mark
        // is its own child and the row's name stays what the device is called.
        let star = gtk::Image::from_icon_name("starred-symbolic");
        star.update_property(&[gtk::accessible::Property::Label(&tr("Favorite"))]);
        star.set_visible(false);
        let heading = flyout::line();
        heading.set_spacing(4);
        heading.append(&star);
        heading.append(&label);
        let subtitle = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        subtitle.add_css_class("bt-secondary");
        labels.append(&heading);
        labels.append(&subtitle);
        h.append(&labels);
        h.append(&gtk::Image::from_icon_name("go-next-symbolic"));
        button.set_child(Some(&h));
        let p = path.to_owned();
        let weak = Rc::downgrade(app);
        let n = nav.map(Rc::downgrade);
        button.connect_clicked(move |b| {
            if let Some(app) = weak.upgrade() {
                if let Some(nav) = n.as_ref().and_then(|n| n.upgrade()) {
                    nav.open(&app, &p, b)
                } else {
                    show_detail(&app, &p);
                }
            }
        });
        root.append(&button);
        let connect = gtk::Button::new();
        connect.set_valign(gtk::Align::Center);
        connect.add_css_class("flat");
        let p = path.to_owned();
        let weak = Rc::downgrade(app);
        connect.connect_clicked(move |b| {
            if let Some(app) = weak.upgrade() {
                let action = app
                    .state
                    .borrow()
                    .bluetooth
                    .devices
                    .iter()
                    .find(|d| d.path == p)
                    .map(connection);
                if let Some(action) = action {
                    app.execute(action, Some(b.clone().upcast()));
                }
            }
        });
        root.append(&connect);
        Self {
            root: if nav.is_some() {
                flyout::compound_row(&root).upcast()
            } else {
                root.upcast()
            },
            icon,
            star,
            label,
            subtitle,
            connect,
            last: None,
        }
    }
    pub fn update(&mut self, s: &Snapshot, d: &BluetoothDevice) {
        let haptic = verified(s, d);
        let parts = if let Some(percent) = haptic.and_then(|h| h.battery) {
            vec![BatteryPart {
                id: "device".into(),
                label: "Battery".into(),
                percent,
                charging: None,
            }]
        } else {
            d.batteries()
        };
        let key = (
            display_name(s, d),
            haptic.is_none().then(|| d.icon.clone()),
            d.connected,
            d.paired,
            d.preferences.favorite,
            parts,
        );
        if self.last.as_ref() == Some(&key) {
            return;
        }
        self.label.set_text(&key.0);
        self.star.set_visible(d.preferences.favorite);
        if self
            .last
            .as_ref()
            .is_none_or(|old| old.0 != key.0 || old.1 != key.1)
        {
            if let Some(h) = haptic {
                self.icon
                    .set_icon_name(Some(super::super::haptics::device_symbol(h)));
                self.icon.add_css_class("accent");
            } else {
                self.icon.remove_css_class("accent");
                let icon = format!("{}-symbolic", d.icon.trim_end_matches("-symbolic"));
                self.icon.set_icon_name(Some(
                    if gtk::IconTheme::for_display(&self.icon.display()).has_icon(&icon) {
                        &icon
                    } else {
                        "bluetooth-active-symbolic"
                    },
                ));
            }
        }
        highlight_icon(&self.icon, d.connected);
        let (state, action, icon) = if d.connected {
            ("Connected", "Disconnect", "network-offline-symbolic")
        } else if d.paired {
            ("Saved", "Connect", "network-transmit-receive-symbolic")
        } else {
            (
                flyout::mark("Nearby"),
                flyout::mark("Pair"),
                "list-add-symbolic",
            )
        };
        self.connect.set_icon_name(icon);
        let action = tr(action);
        self.connect.set_tooltip_text(Some(&action));
        self.connect
            .update_property(&[gtk::accessible::Property::Label(&format!(
                "{action} {}",
                key.0
            ))]);
        clear(&self.subtitle);
        if key.5.len() <= 1 {
            let l = description(state);
            l.set_wrap(false);
            self.subtitle.append(&l);
        }
        if !key.5.is_empty() {
            self.subtitle.append(&battery::group(&key.5, true));
        }
        self.last = Some(key);
    }
}
