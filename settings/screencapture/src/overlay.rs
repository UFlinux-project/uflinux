//! Print Screen overlay. All per-shot adjustments stay local to this chooser.
use crate::backend::{Region, Target};
use crate::{selection, shell, still, tr};
use gtk::{gdk, prelude::*};
use settings_core::{AudioSource, CaptureTarget, ScreenCapture};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub enum Choice {
    Still(Target),
    Video(Target),
    Cancel,
}

#[derive(Clone, Copy, Default)]
pub struct Adjustments {
    pub cursor: Option<bool>,
    pub delay: Option<u8>,
    pub audio: Option<AudioSource>,
}
impl Adjustments {
    pub fn apply(self, prefs: &mut ScreenCapture) {
        if let Some(cursor) = self.cursor {
            prefs.include_cursor = cursor
        }
        if let Some(delay) = self.delay {
            prefs.delay_seconds = delay
        }
        if let Some(audio) = self.audio {
            prefs.audio_source = audio
        }
    }
}

type Done = Rc<RefCell<Option<Box<dyn FnOnce(Choice, Adjustments, gdk::Monitor)>>>>;
struct Controls {
    screen: gtk::ToggleButton,
    window: gtk::ToggleButton,
    area: gtk::ToggleButton,
    record: gtk::ToggleButton,
    dim: gtk::Box,
    selection: gtk::DrawingArea,
    hint: gtk::Label,
    strip: gtk::ScrolledWindow,
    cards: gtk::Box,
    outline: gtk::DrawingArea,
    bounds: Rc<Cell<Option<(i32, i32, i32, i32)>>>,
    id: RefCell<Option<String>>,
    region: RefCell<Option<Region>>,
    capture: gtk::Button,
    monitor: gdk::Monitor,
    audio: gtk::Box,
    delay: gtk::Box,
    stack: gtk::Box,
    selector: gtk::DropDown,
}
impl Controls {
    fn target(&self) -> Option<Target> {
        let name = self
            .monitor
            .connector()
            .map(String::from)
            .unwrap_or_default();
        if self.area.is_active() {
            return self.region.borrow().clone().map(|r| Target::Area(name, r));
        }
        if self.window.is_active() {
            return self.id.borrow().clone().map(Target::Window);
        }
        Some(Target::Screen(name, self.monitor.geometry()))
    }
    fn update(&self) {
        let video = self.record.is_active();
        let area = self.area.is_active();
        let window = self.window.is_active();
        let screen = self.screen.is_active();
        self.selector
            .set_visible(!window && self.selector.model().is_some_and(|m| m.n_items() > 1));
        self.selection.set_visible(area);
        self.dim.set_visible(!area);
        if screen {
            self.dim.add_css_class("selected-monitor")
        } else {
            self.dim.remove_css_class("selected-monitor")
        }
        self.outline.set_visible(window);
        self.audio.set_visible(video);
        self.delay.set_visible(!video);
        self.strip
            .set_visible(window && self.cards.first_child().is_some());
        let empty = self.region.borrow().is_none();
        self.hint
            .set_visible((area && empty) || (window && self.cards.first_child().is_none()));
        if area {
            self.hint.set_text(&tr("Drag to select an area"));
        }
        if video {
            self.capture.add_css_class("video")
        } else {
            self.capture.remove_css_class("video")
        }
        let label = if video {
            tr("Start Recording")
        } else {
            tr("Capture")
        };
        accessible(&self.capture, &label);
        self.capture.set_sensitive(self.target().is_some());
        let height = self.monitor.geometry().height();
        let top = area
            && self
                .region
                .borrow()
                .as_ref()
                .is_some_and(|r| r.y + r.height > height - 160 && r.y > height - r.y - r.height);
        self.stack.set_valign(if top {
            gtk::Align::Start
        } else {
            gtk::Align::End
        });
    }

    fn highlight(self: &Rc<Self>, id: String) {
        self.id.replace(Some(id.clone()));
        self.bounds.set(None);
        self.outline.queue_draw();
        self.update();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let bounds = still::bounds(&id).await;
            if let Some(c) = weak.upgrade()
                && c.id.borrow().as_ref() == Some(&id)
            {
                c.bounds.set(bounds);
                c.outline.queue_draw();
            }
        });
    }
}
fn accessible(widget: &impl IsA<gtk::Widget>, label: &str) {
    widget.set_tooltip_text(Some(label));
    widget
        .as_ref()
        .update_property(&[gtk::accessible::Property::Label(label)]);
}
fn toggle(icon: &str, name: &str, caption: bool) -> gtk::ToggleButton {
    let b = gtk::ToggleButton::new();
    let contents = gtk::Box::new(gtk::Orientation::Vertical, 3);
    contents.set_valign(gtk::Align::Center);
    if icon == "area" {
        let icon = gtk::DrawingArea::builder()
            .content_width(24)
            .content_height(22)
            .halign(gtk::Align::Center)
            .build();
        icon.set_draw_func(|widget, cr, _, _| {
            let color = widget.color();
            cr.set_source_rgba(
                color.red().into(),
                color.green().into(),
                color.blue().into(),
                color.alpha().into(),
            );
            cr.set_line_width(1.8);
            cr.set_dash(&[3., 2.], 0.);
            cr.rectangle(3., 4., 18., 14.);
            let _ = cr.stroke();
            for (x, y) in [(1., 2.), (19., 2.), (1., 16.), (19., 16.)] {
                cr.rectangle(x, y, 4., 4.);
            }
            let _ = cr.fill();
        });
        contents.append(&icon);
    } else {
        let image = gtk::Image::from_icon_name(icon);
        image.set_pixel_size(22);
        contents.append(&image);
    }
    let title = tr(name);
    if caption {
        contents.append(&gtk::Label::new(Some(&title)));
        b.add_css_class("target");
    }
    b.set_child(Some(&contents));
    accessible(&b, &title);
    b
}
fn preference(parent: &gtk::Box, name: &str, widget: &impl IsA<gtk::Widget>) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    let label = gtk::Label::new(Some(&tr(name)));
    label.set_hexpand(true);
    label.set_xalign(0.);
    label.set_mnemonic_widget(Some(widget));
    row.append(&label);
    row.append(widget);
    parent.append(&row);
    row
}

pub fn show(
    monitor: &gdk::Monitor,
    prefs: ScreenCapture,
    recording_allowed: bool,
    direct: Option<bool>,
    done: impl FnOnce(Choice, Adjustments, gdk::Monitor) + 'static,
) {
    present(
        monitor,
        prefs,
        recording_allowed,
        direct,
        direct == Some(true),
        Rc::new(Cell::new(Adjustments::default())),
        Rc::new(RefCell::new(Some(Box::new(done)))),
    );
}

fn present(
    monitor: &gdk::Monitor,
    prefs: ScreenCapture,
    available: bool,
    direct: Option<bool>,
    video: bool,
    edits: Rc<Cell<Adjustments>>,
    once: Done,
) {
    let surface = gtk::Window::new();
    shell::popup(&surface, monitor, shell::Keyboard::Exclusive);

    let geometry = monitor.geometry();
    let overlay = gtk::Overlay::new();
    let dim = gtk::Box::new(gtk::Orientation::Vertical, 0);
    dim.add_css_class("uflinux-capture-dim");
    overlay.set_child(Some(&dim));
    let stack = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::End)
        .margin_top(28)
        .margin_bottom(58)
        .build();
    let hint = gtk::Label::builder()
        .halign(gtk::Align::Center)
        .css_classes(["capture-hint"])
        .build();
    stack.append(&hint);
    let cards = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let strip = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(true)
        .propagate_natural_height(true)
        .max_content_width((geometry.width() - 80).clamp(160, 840))
        .halign(gtk::Align::Center)
        .child(&cards)
        .css_classes(["uflinux-capture-card"])
        .build();
    stack.append(&strip);
    let monitors = monitor.display().monitors();
    let outputs = (0..monitors.n_items())
        .filter_map(|i| monitors.item(i).and_downcast::<gdk::Monitor>())
        .collect::<Vec<_>>();
    let names = outputs
        .iter()
        .map(|m| {
            format!(
                "{}  ·  {}",
                m.model().unwrap_or_default(),
                m.connector().unwrap_or_default()
            )
        })
        .collect::<Vec<_>>();
    let selector =
        gtk::DropDown::from_strings(&names.iter().map(String::as_str).collect::<Vec<_>>());
    selector.set_halign(gtk::Align::Center);
    selector.set_selected(outputs.iter().position(|m| m == monitor).unwrap_or(0) as u32);
    accessible(&selector, &tr("Display"));
    stack.append(&selector);

    let toolbar = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .halign(gtk::Align::Center)
        .css_classes(["uflinux-capture-card", "capture-toolbar"])
        .build();
    stack.append(&toolbar);
    let screenshot = toggle("camera-photo-symbolic", "Screenshot", false);
    let record = toggle("camera-video-symbolic", "Record", false);
    record.set_group(Some(&screenshot));
    record.set_sensitive(available);
    record.set_visible(available && direct.is_none() || direct == Some(true));
    screenshot.set_visible(direct != Some(true));
    record.set_active(video);
    screenshot.set_active(!video);
    toolbar.append(&screenshot);
    toolbar.append(&record);
    toolbar.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    let captions = geometry.width() >= 640;
    let screen = toggle("video-display-symbolic", "Screen", captions);
    let window = toggle("focus-windows-symbolic", "Window", captions);
    let area = toggle("area", "Area", captions);
    window.set_group(Some(&screen));
    area.set_group(Some(&screen));
    match prefs.target {
        CaptureTarget::Area => area.set_active(true),
        CaptureTarget::Window => window.set_active(true),
        CaptureTarget::Screen => screen.set_active(true),
    }
    toolbar.append(&screen);
    toolbar.append(&window);
    toolbar.append(&area);
    toolbar.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    let capture = gtk::Button::builder()
        .valign(gtk::Align::Center)
        .css_classes(["shutter"])
        .build();
    capture.set_child(Some(
        &gtk::Box::builder().css_classes(["shutter-core"]).build(),
    ));
    toolbar.append(&capture);
    surface.set_default_widget(Some(&capture));

    let menu = gtk::MenuButton::builder()
        .icon_name("emblem-system-symbolic")
        .valign(gtk::Align::Center)
        .build();
    accessible(&menu, &tr("Capture options"));
    let popover = gtk::Popover::new();
    popover.set_position(gtk::PositionType::Top);
    let options = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_start(8)
        .margin_end(8)
        .margin_top(8)
        .margin_bottom(8)
        .build();
    let cursor = gtk::Switch::builder()
        .active(prefs.include_cursor)
        .valign(gtk::Align::Center)
        .build();
    preference(&options, "Include mouse cursor", &cursor);
    let delay = gtk::SpinButton::with_range(0., settings_core::MAX_DELAY_SECONDS.into(), 1.);
    delay.set_value(prefs.delay_seconds.into());
    let timer = preference(&options, "Delay (seconds)", &delay);
    let sources = [
        AudioSource::None,
        AudioSource::Output,
        AudioSource::Input,
        AudioSource::OutputAndInput,
    ];
    let labels = sources.map(|s| tr(s.label()));
    let source =
        gtk::DropDown::from_strings(&labels.iter().map(String::as_str).collect::<Vec<_>>());
    source.set_selected(
        sources
            .iter()
            .position(|s| *s == prefs.audio_source)
            .unwrap_or(0) as u32,
    );
    let audio = preference(&options, "Audio", &source);
    cursor.connect_active_notify({
        let edits = edits.clone();
        move |c| {
            edits.set(Adjustments {
                cursor: Some(c.is_active()),
                ..edits.get()
            })
        }
    });
    delay.connect_value_changed({
        let edits = edits.clone();
        move |c| {
            edits.set(Adjustments {
                delay: Some(c.value_as_int() as u8),
                ..edits.get()
            })
        }
    });
    source.connect_selected_notify({
        let edits = edits.clone();
        move |c| {
            edits.set(Adjustments {
                audio: sources.get(c.selected() as usize).copied(),
                ..edits.get()
            })
        }
    });
    popover.set_child(Some(&options));
    menu.set_popover(Some(&popover));
    toolbar.append(&menu);
    let cancel = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .valign(gtk::Align::Center)
        .build();
    accessible(&cancel, &tr("Cancel"));
    toolbar.append(&cancel);

    let outline = gtk::DrawingArea::new();
    outline.set_can_target(false);
    let bounds = Rc::new(Cell::new(None::<(i32, i32, i32, i32)>));
    let rect = bounds.clone();
    outline.set_draw_func(move |_, cr, _, _| {
        if let Some((x, y, w, h)) = rect.get()
            && w > 0
            && h > 0
        {
            cr.rectangle(
                (x - geometry.x()).into(),
                (y - geometry.y()).into(),
                w.into(),
                h.into(),
            );
            cr.set_source_rgba(0.23, 0.58, 1., 0.15);
            let _ = cr.fill_preserve();
            cr.set_source_rgb(0.23, 0.60, 1.);
            cr.set_line_width(3.);
            let _ = cr.stroke();
        }
    });
    let controls = Rc::new_cyclic(|weak: &std::rc::Weak<Controls>| {
        let weak = weak.clone();
        let selection = selection::area(geometry, monitor.scale(), move |r| {
            if let Some(c) = weak.upgrade() {
                c.region.replace(r);
                c.update();
            }
        });
        Controls {
            screen,
            window,
            area,
            record,
            dim,
            selection,
            hint,
            strip,
            cards,
            outline,
            bounds,
            id: RefCell::new(None),
            region: RefCell::new(None),
            capture,
            monitor: monitor.clone(),
            audio,
            delay: timer,
            stack,
            selector,
        }
    });
    overlay.add_overlay(&controls.selection);
    overlay.add_overlay(&controls.outline);
    overlay.add_overlay(&controls.stack);
    surface.set_child(Some(&overlay));
    let switching = Rc::new(Cell::new(false));
    surface.connect_close_request({
        let c = controls.clone();
        let once = once.clone();
        let switching = switching.clone();
        move |_| {
            if !switching.get()
                && let Some(done) = once.borrow_mut().take()
            {
                done(Choice::Cancel, Adjustments::default(), c.monitor.clone());
            }
            glib::Propagation::Proceed
        }
    });
    cancel.connect_clicked({
        let surface = surface.downgrade();
        move |_| {
            if let Some(s) = surface.upgrade() {
                s.close();
            }
        }
    });
    controls.selector.connect_selected_notify({
        let surface = surface.downgrade();
        let weak = Rc::downgrade(&controls);
        let once = once.clone();
        let edits = edits.clone();
        move |d| {
            let (Some(s), Some(c), Some(m)) = (
                surface.upgrade(),
                weak.upgrade(),
                outputs.get(d.selected() as usize),
            ) else {
                return;
            };
            if !m.is_valid() || m == &c.monitor {
                return;
            }
            let mut next = prefs.clone();
            edits.get().apply(&mut next);
            next.target = if c.area.is_active() {
                CaptureTarget::Area
            } else {
                CaptureTarget::Screen
            };
            switching.set(true);
            s.close();
            present(
                m,
                next,
                available,
                direct,
                c.record.is_active(),
                edits.clone(),
                once.clone(),
            );
        }
    });
    controls.capture.connect_clicked({
        let surface = surface.downgrade();
        let weak = Rc::downgrade(&controls);
        move |_| {
            let (Some(s), Some(c)) = (surface.upgrade(), weak.upgrade()) else {
                return;
            };
            let Some(target) = c.target() else { return };
            let Some(done) = once.borrow_mut().take() else {
                return;
            };
            let choice = if c.record.is_active() {
                Choice::Video(target)
            } else {
                Choice::Still(target)
            };
            s.close();
            gtk::prelude::WidgetExt::display(&s).sync();
            done(choice, edits.get(), c.monitor.clone());
        }
    });
    for b in [
        &controls.screen,
        &controls.area,
        &controls.window,
        &controls.record,
    ] {
        let weak = Rc::downgrade(&controls);
        b.connect_toggled(move |_| {
            if let Some(c) = weak.upgrade() {
                c.update();
            }
        });
    }
    let key = gtk::EventControllerKey::new();
    key.set_propagation_phase(gtk::PropagationPhase::Capture);
    key.connect_key_pressed({
        let weak = Rc::downgrade(&controls);
        let surface = surface.downgrade();
        move |_, key, _, _| {
            if key == gdk::Key::Escape {
                if popover.is_visible() {
                    popover.popdown()
                } else if let Some(s) = surface.upgrade() {
                    s.close();
                }
                return glib::Propagation::Stop;
            }
            if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter)
                && !popover.is_visible()
                && let Some(c) = weak.upgrade()
                && c.capture.is_sensitive()
            {
                c.capture.emit_clicked();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }
    });
    surface.add_controller(key);
    let weak = Rc::downgrade(&controls);
    let loaded = Cell::new(false);
    let load = move || {
        if loaded.replace(true) {
            return;
        }
        let weak = weak.clone();
        glib::spawn_future_local(async move {
            load_windows(weak).await;
        });
    };
    if controls.window.is_active() {
        load();
    }
    controls.window.connect_toggled(move |b| {
        if b.is_active() {
            load();
        }
    });
    controls.update();
    surface.present();
}

async fn load_windows(weak: std::rc::Weak<Controls>) {
    if let Some(c) = weak.upgrade() {
        c.hint.set_text(&tr("Finding windows…"));
    }
    let windows = gio::spawn_blocking(still::windows)
        .await
        .unwrap_or_else(|_| Err(crate::mark("Window discovery was interrupted").into()));
    let Some(c) = weak.upgrade() else { return };
    let windows = match windows {
        Ok(w) if !w.is_empty() => w,
        Ok(_) => {
            c.hint.set_text(&tr("No windows available"));
            return;
        }
        Err(e) => {
            c.hint.set_text(&tr(&e));
            return;
        }
    };
    let mut first = None;
    let mut previews = Vec::new();
    for window in windows {
        let b = gtk::ToggleButton::new();
        let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let picture = gtk::Picture::new();
        picture.set_content_fit(gtk::ContentFit::Contain);
        picture.set_size_request(172, 100);
        picture.set_can_shrink(true);
        column.append(&picture);
        let title = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        let icon = gtk::Image::from_icon_name(&window.app);
        if !gtk::IconTheme::for_display(&c.monitor.display()).has_icon(&window.app) {
            icon.set_icon_name(Some("application-x-executable-symbolic"));
        }
        title.append(&icon);
        title.append(
            &gtk::Label::builder()
                .label(&window.label)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .max_width_chars(16)
                .build(),
        );
        column.append(&title);
        b.set_child(Some(&column));
        accessible(&b, &window.label);
        b.set_group(first.as_ref());
        b.connect_toggled({
            let id = window.identifier.clone();
            let weak = weak.clone();
            move |b| {
                if b.is_active()
                    && let Some(c) = weak.upgrade()
                {
                    c.highlight(id.clone());
                }
            }
        });
        c.cards.append(&b);
        if first.is_none() {
            b.set_active(true);
            first = Some(b);
        }
        previews.push((window.identifier, picture.downgrade()));
    }
    c.update();
    drop(c);
    // Keep at most one snapshot in flight and never poll idle windows.
    for (id, picture) in previews {
        if weak.strong_count() == 0 {
            break;
        }
        let limit = still::bounds(&id)
            .await
            .filter(|b| b.2 > 0 && b.3 > 0)
            .map(|(_, _, w, h)| {
                let scale = (172. / w as f64).min(100. / h as f64);
                (
                    (w as f64 * scale).round().max(1.) as u32,
                    (h as f64 * scale).round().max(1.) as u32,
                )
            })
            .unwrap_or((172, 100));
        if let Ok(Ok((w, h, pixels))) =
            gio::spawn_blocking(move || still::preview(&id, limit)).await
            && let Some(picture) = picture.upgrade()
        {
            let texture = gdk::MemoryTexture::new(
                w,
                h,
                gdk::MemoryFormat::R8g8b8a8,
                &glib::Bytes::from_owned(pixels),
                w as usize * 4,
            );
            picture.set_paintable(Some(&texture));
        }
    }
}
