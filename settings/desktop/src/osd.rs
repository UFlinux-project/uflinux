use std::{cell::RefCell, rc::Rc, time::Duration};

use gtk::{gdk, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use uflinux_settings_daemon::HotkeyFeedback;

const DISMISS_AFTER: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub struct Osd {
    card: RefCell<Option<Card>>,
    timer: RefCell<Option<glib::SourceId>>,
}

impl Osd {
    pub fn show(self: &Rc<Self>, application: &gtk::Application, feedback: HotkeyFeedback) {
        let Some(display) = gdk::Display::default() else {
            return;
        };
        let monitors = display.monitors();
        if (!gtk4_layer_shell::is_supported() && !uflinux_settings_daemon::compositor::active())
            || monitors.n_items() == 0
        {
            return;
        }
        let monitor = match &feedback {
            HotkeyFeedback::Brightness {
                connector: Some(connector),
                ..
            } => monitors
                .iter::<gdk::Monitor>()
                .filter_map(Result::ok)
                .find(|monitor| monitor.connector().as_deref() == Some(connector)),
            _ => None,
        };
        if self
            .card
            .borrow()
            .as_ref()
            .is_some_and(|card| card.monitor != monitor)
        {
            self.dismiss();
        }
        let window = {
            let mut shown = self.card.borrow_mut();
            let card = match &mut *shown {
                Some(card) => card,
                slot @ None => {
                    let card = Card::new(application, monitor);
                    let weak = Rc::downgrade(self);
                    card.window.connect_close_request(move |_| {
                        if let Some(osd) = weak.upgrade() {
                            osd.dismiss();
                        }
                        glib::Propagation::Stop
                    });
                    let weak = Rc::downgrade(self);
                    card.window.connect_unrealize(move |window| {
                        let Some(osd) = weak.upgrade() else { return };
                        if !osd.has_window(window) {
                            return;
                        }
                        // Layer shell can rebuild the GTK surface on output
                        // removal. Let it finish before destroying the window.
                        let weak = Rc::downgrade(&osd);
                        let window = window.downgrade();
                        glib::idle_add_local_once(move || {
                            if let (Some(osd), Some(window)) = (weak.upgrade(), window.upgrade())
                                && osd.has_window(&window)
                            {
                                osd.dismiss();
                            }
                        });
                    });
                    slot.insert(card)
                }
            };
            card.update(feedback, monitors.n_items() > 1 || card.monitor.is_none());
            card.window.clone()
        };

        self.cancel_timer();
        let weak = Rc::downgrade(self);
        self.timer.replace(Some(glib::timeout_add_local_once(
            DISMISS_AFTER,
            move || {
                if let Some(osd) = weak.upgrade() {
                    osd.timer.take();
                    osd.dismiss();
                }
            },
        )));
        if !window.is_visible() {
            window.set_visible(true);
        }
    }

    fn cancel_timer(&self) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
    }

    fn has_window(&self, window: &gtk::ApplicationWindow) -> bool {
        self.card
            .borrow()
            .as_ref()
            .is_some_and(|card| card.window == *window)
    }

    pub fn dismiss(&self) {
        self.cancel_timer();
        if let Some(card) = self.card.take() {
            card.window.destroy();
        }
    }
}

struct Card {
    window: gtk::ApplicationWindow,
    monitor: Option<gdk::Monitor>,
    icon: gtk::Image,
    title: gtk::Label,
    display: gtk::Label,
    value: gtk::Label,
    level: gtk::ProgressBar,
}

impl Card {
    fn new(application: &gtk::Application, monitor: Option<gdk::Monitor>) -> Self {
        let window = gtk::ApplicationWindow::builder()
            .application(application)
            .title(crate::tr("On-screen display"))
            .decorated(false)
            .resizable(false)
            .default_width(248)
            .css_classes(["uflinux-osd-window"])
            .build();
        if gtk4_layer_shell::is_supported() {
            window.init_layer_shell();
            window.set_namespace(Some("uflinux-osd"));
            // UFlinux chooses the output under the pointer for an unspecified output.
            if let Some(monitor) = &monitor {
                window.set_monitor(Some(monitor));
            }
            window.set_layer(Layer::Overlay);
            window.set_anchor(Edge::Bottom, true);
            window.set_margin(Edge::Bottom, crate::popup::PANEL_GAP);
            window.set_exclusive_zone(0);
            window.set_keyboard_mode(KeyboardMode::None);
        }
        if !gtk4_layer_shell::is_supported() && uflinux_settings_daemon::compositor::active() {
            let connector = monitor
                .as_ref()
                .and_then(|m| m.connector())
                .unwrap_or_default();
            window.set_title(Some(&format!("uflinux:osd:{connector}")));
        }
        window.set_focusable(false);
        window.connect_realize(|window| {
            if let Some(surface) = window.surface() {
                surface.set_input_region(Some(&gtk::cairo::Region::create()));
            }
        });

        let icon = gtk::Image::builder().pixel_size(24).build();
        let title = gtk::Label::builder()
            .xalign(0.)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build();
        let value = gtk::Label::builder()
            .css_classes(["uflinux-osd-value"])
            .build();
        let display = gtk::Label::builder()
            .xalign(0.)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["dim-label"])
            .build();
        let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
        text.set_hexpand(true);
        text.append(&title);
        text.append(&display);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        header.append(&icon);
        header.append(&text);
        header.append(&value);
        let level = gtk::ProgressBar::new();
        let body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["uflinux-osd-card"])
            .build();
        body.append(&header);
        body.append(&level);
        window.set_child(Some(&body));
        Self {
            window,
            monitor,
            icon,
            title,
            display,
            value,
            level,
        }
    }

    fn update(&self, feedback: HotkeyFeedback, show_display: bool) {
        let display = match &feedback {
            HotkeyFeedback::Brightness { display, .. } if show_display => Some(
                display
                    .clone()
                    .unwrap_or_else(|| crate::tr("Built-in display")),
            ),
            _ => None,
        };
        self.display.set_visible(display.is_some());
        if let Some(display) = display {
            self.display.set_label(&display);
        }
        let (icon, title, value, level, muted) = match feedback {
            HotkeyFeedback::Volume { percent, muted } => (
                volume_icon(percent, muted),
                if muted {
                    crate::tr("Sound muted")
                } else {
                    crate::tr("Volume")
                },
                format!("{}%", uflinux_locale::format::number(percent, 0)),
                Some(percent),
                muted,
            ),
            HotkeyFeedback::Microphone { muted } => (
                if muted {
                    "microphone-sensitivity-muted-symbolic"
                } else {
                    "microphone-sensitivity-high-symbolic"
                },
                crate::tr("Microphone"),
                if muted {
                    crate::tr("Off")
                } else {
                    crate::tr("On")
                },
                None,
                muted,
            ),
            HotkeyFeedback::Brightness { percent, .. } => (
                "display-brightness-symbolic",
                crate::tr("Brightness"),
                format!("{}%", uflinux_locale::format::number(percent, 0)),
                Some(percent),
                false,
            ),
        };
        self.icon.set_icon_name(Some(icon));
        self.title.set_label(&title);
        self.value.set_label(&value);
        self.level.set_visible(level.is_some());
        if let Some(percent) = level {
            self.level.set_fraction((percent / 100.).clamp(0., 1.));
        }
        if muted {
            self.window.add_css_class("muted");
        } else {
            self.window.remove_css_class("muted");
        }
    }
}

fn volume_icon(percent: f64, muted: bool) -> &'static str {
    if muted || percent == 0. {
        "audio-volume-muted-symbolic"
    } else if percent <= 33. {
        "audio-volume-low-symbolic"
    } else if percent <= 66. {
        "audio-volume-medium-symbolic"
    } else {
        "audio-volume-high-symbolic"
    }
}

#[gtk::test]
#[ignore = "requires a fresh UFlinux test session with layer shell access"]
fn brightness_osd_tracks_the_changed_output() {
    // Start with a single virtual monitor in a fresh UFlinux test session.
    assert!(
        gtk4_layer_shell::is_supported(),
        "run the test binary as /usr/bin/uflinux-desktop in a disposable test image"
    );
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).unwrap();
    let output = |width: u32, height: u32| {
        bus.call_sync(
            Some("org.uflinux.Compositor1"),
            "/org/uflinux/Compositor1",
            "org.uflinux.Compositor1",
            "TestOutput",
            Some(&(width, height).to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            5000,
            gio::Cancellable::NONE,
        )
        .unwrap();
        glib::MainContext::default().block_on(glib::timeout_future(Duration::from_millis(250)));
    };
    output(1280, 720);

    let application = gtk::Application::builder()
        .application_id("org.uflinux.TestBrightnessOsd")
        .build();
    application.register(gio::Cancellable::NONE).unwrap();
    let osd = Rc::new(Osd::default());
    let update = |percent| {
        osd.show(
            &application,
            HotkeyFeedback::Brightness {
                percent,
                connector: Some("Meta-1".into()),
                display: Some("Studio monitor (Meta-1)".into()),
            },
        );
        glib::MainContext::default().block_on(glib::timeout_future(Duration::from_millis(150)));
    };
    update(55.);
    let first = {
        let current = osd.card.borrow();
        let card = current.as_ref().unwrap();
        assert_eq!(
            card.monitor.as_ref().unwrap().connector().as_deref(),
            Some("Meta-1")
        );
        assert_eq!(card.display.label(), "Studio monitor (Meta-1)");
        card.window.clone()
    };
    update(60.);
    assert!(osd.has_window(&first));

    output(0, 0);
    assert!(osd.card.borrow().is_none());
    update(65.);
    let current = osd.card.borrow();
    let fallback = current.as_ref().unwrap();
    assert!(fallback.monitor.is_none());
    assert!(fallback.display.is_visible());
    assert_eq!(fallback.display.label(), "Studio monitor (Meta-1)");
    drop(current);
    osd.dismiss();
}
