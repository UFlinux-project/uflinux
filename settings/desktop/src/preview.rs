//! One hover surface per output. A pending card is built offscreen while
//! the last card stays mapped. Only the current hover can replace it.
use super::Panel;
use crate::thumbnails;
use gtk::{gdk, prelude::*};

/// Marks a literal as interface text for the message extractor; see `desktop/src/panel.rs`.
const fn mark(text: &str) -> &str {
    text
}
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    time::{Duration, Instant},
};
use uflinux_desktop::{
    taskbar::{Group, Window},
    toplevel::Command,
};

const INTENT: Duration = Duration::from_millis(80);
const DWELL: Duration = Duration::from_millis(250);
const SWITCH: Duration = Duration::from_millis(100);
const GRACE: Duration = Duration::from_millis(250);
// Six pixels of padding on either side of the 256 × 144 image.
const WIDTH: i32 = 268;
const GAP: i32 = 6;
const NAV_WIDTH: i32 = 28;
const MAX_VISIBLE: i32 = 4;
// Each output can have a pending and a visible card. Account for all of
// them together without keeping any GTK objects alive.
thread_local! {
    static CARDS: RefCell<Vec<Weak<Card>>> = const { RefCell::new(Vec::new()) };
}

#[derive(Default)]
struct Timer(Rc<Cell<Option<glib::SourceId>>>);
impl Timer {
    fn cancel(&self) {
        if let Some(id) = self.0.take() {
            id.remove();
        }
    }

    fn arm(
        &self,
        owner: &Rc<Preview>,
        delay: Duration,
        action: impl FnOnce(Rc<Preview>) + 'static,
    ) {
        self.cancel();
        let weak = Rc::downgrade(owner);
        let source = self.0.clone();
        let id = glib::timeout_add_local_once(delay, move || {
            source.take();
            if let Some(owner) = weak.upgrade() {
                action(owner);
            }
        });
        self.0.set(Some(id));
    }
}
impl Drop for Timer {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub(super) struct Preview {
    pub(super) popup: gtk::Popover,
    panel: Weak<Panel>,
    monitor: gdk::Monitor,
    pending: RefCell<Option<Rc<Card>>>,
    shown: RefCell<Option<Rc<Card>>>,
    intent: Timer,
    reveal: Timer,
    dismiss: Timer,
}

impl Preview {
    pub(super) fn new(panel: &Rc<Panel>, tasks: &gtk::Box, monitor: &gdk::Monitor) -> Rc<Self> {
        // A pointer grab would generate leave/enter at the anchor on popup.
        let popup = gtk::Popover::builder()
            .has_arrow(false)
            .autohide(false)
            .position(gtk::PositionType::Top)
            .build();
        popup.add_css_class("uflinux-popup-surface");
        popup.add_css_class("uflinux-preview-popup");
        popup.set_parent(tasks);
        let owner = Rc::new(Self {
            popup,
            panel: Rc::downgrade(panel),
            monitor: monitor.clone(),
            pending: RefCell::default(),
            shown: RefCell::default(),
            intent: Timer::default(),
            reveal: Timer::default(),
            dismiss: Timer::default(),
        });
        let weak = Rc::downgrade(&owner);
        let app = panel.app.clone();
        owner.popup.connect_hide(move |popup| {
            if let Some(owner) = weak.upgrade() {
                owner.reset();
            }
            popup.set_child(None::<&gtk::Widget>);
            if let Some(app) = app.upgrade() {
                app.task_closed();
            }
        });
        // Observe the entire popup, including its interactive descendants,
        // before a button or the scroller can consume pointer events.
        let motion = gtk::EventControllerMotion::new();
        motion.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&owner);
        motion.connect_contains_pointer_notify(move |motion| {
            if let Some(owner) = weak.upgrade() {
                if motion.contains_pointer() {
                    owner.dismiss.cancel();
                    owner.cancel_pending();
                } else {
                    owner.leave();
                }
            }
        });
        owner.popup.add_controller(motion);
        owner
    }

    pub(super) fn attach(self: &Rc<Self>, button: &gtk::Button, menu: &gtk::Popover, id: &str) {
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        let menu = menu.downgrade();
        let id = id.to_owned();
        motion.connect_enter(move |motion, _, _| {
            let Some(owner) = weak.upgrade() else { return };
            let Some(anchor) = motion.widget() else {
                return;
            };
            if menu.upgrade().is_some_and(|menu| menu.is_visible()) {
                return;
            }
            owner.enter(&anchor, &id);
        });
        let weak = Rc::downgrade(self);
        motion.connect_leave(move |_| {
            if let Some(owner) = weak.upgrade() {
                owner.leave();
            }
        });
        button.add_controller(motion);
    }

    fn cancel_pending(&self) {
        self.intent.cancel();
        self.reveal.cancel();
        self.pending.take();
    }

    fn reset(&self) {
        self.cancel_pending();
        self.dismiss.cancel();
        self.shown.take();
    }

    pub(super) fn close(&self) {
        self.reset();
        if self.popup.get_visible() {
            self.popup.popdown();
        }
    }

    fn leave(self: &Rc<Self>) {
        self.cancel_pending();
        if self.shown.borrow().is_some() {
            self.dismiss.arm(self, GRACE, |owner| {
                // The anchor and popup have separate Wayland surfaces. A
                // late leave from the anchor must not dismiss a hovered card.
                if let Some(surface) = owner.popup.surface()
                    && let Some(pointer) = surface
                        .display()
                        .default_seat()
                        .and_then(|seat| seat.pointer())
                    && pointer.surface_at_position().0.as_ref() == Some(&surface)
                {
                    return;
                }
                owner.close();
            });
        }
    }

    fn enter(self: &Rc<Self>, anchor: &gtk::Widget, id: &str) {
        self.cancel_pending();
        let switching = self.shown.borrow().is_some();
        if self
            .shown
            .borrow()
            .as_ref()
            .is_some_and(|card| card.id == id)
        {
            self.dismiss.cancel();
            return;
        }
        let started = Instant::now();
        let anchor = anchor.downgrade();
        let id = id.to_owned();
        self.intent.arm(self, INTENT, move |owner| {
            let Some(panel) = owner.panel.upgrade() else {
                return;
            };
            let Some(anchor) = anchor.upgrade().filter(|a| a.is_mapped()) else {
                return;
            };
            let Some(group) = panel
                .taskbar
                .borrow()
                .groups()
                .into_iter()
                .find(|g| g.id == id && !g.windows.is_empty())
            else {
                return;
            };
            owner.dismiss.cancel();
            // A card can still be waiting for late frames after the deadline.
            // Retain its painted content during the handoff, but free the
            // capture slot for the newly hovered task.
            if let Some(shown) = owner.shown.borrow().as_ref() {
                shown.request.take();
            }
            let dwell = if switching { SWITCH } else { DWELL };
            let card = Card::new(
                &owner,
                &anchor,
                &group,
                started,
                dwell,
                panel.previews_enabled.get(),
            );
            owner.pending.replace(Some(card.clone()));
            card.capture_visible();
            owner.try_reveal(&card);
        });
    }

    fn try_reveal(self: &Rc<Self>, card: &Rc<Card>) {
        if !self
            .pending
            .borrow()
            .as_ref()
            .is_some_and(|current| Rc::ptr_eq(current, card))
        {
            return;
        }
        let elapsed = card.started.elapsed();
        // A slow capture must never delay activate/close. Tiles reserve the
        // final geometry and show the application icon until pixels arrive.
        let wait = card.dwell;
        if elapsed < wait {
            self.reveal.arm(self, wait - elapsed, |owner| {
                let pending = owner.pending.borrow().clone();
                if let Some(card) = pending {
                    owner.try_reveal(&card);
                }
            });
            return;
        }
        let Some(anchor) = card.anchor.upgrade().filter(|a| a.is_mapped()) else {
            self.close();
            return;
        };
        let Some(parent) = self.popup.parent() else {
            return;
        };
        let Some(rect) = anchor.compute_bounds(&parent) else {
            self.close();
            return;
        };
        self.reveal.cancel();
        self.pending.take();
        self.shown.replace(Some(card.clone()));
        // Meet the button's hit area below its top margin. Anchoring at
        // the panel edge leaves a dead strip on a slow crossing.
        self.popup.set_pointing_to(Some(&gdk::Rectangle::new(
            rect.x().round() as i32,
            rect.y().round() as i32,
            rect.width().round() as i32,
            rect.height().round() as i32,
        )));
        self.popup.set_child(Some(&card.content));
        if !self.popup.get_visible() {
            if let Some(app) = self.panel.upgrade().and_then(|panel| panel.app.upgrade()) {
                app.hide_except_task(&self.popup);
                app.task_opened(self.monitor.connector().as_deref().unwrap_or_default());
            }
            self.popup.popup();
        }
    }

    // Window notifications update titles even after the snapshot worker exits.
    pub(super) fn update(&self, groups: &[Group]) {
        let valid = |card: &Rc<Card>| {
            groups
                .iter()
                .find(|g| g.id == card.id)
                .is_some_and(|group| card.update(group))
        };
        let pending_valid = self.pending.borrow().as_ref().is_none_or(valid);
        let shown_valid = self.shown.borrow().as_ref().is_none_or(valid);
        if !pending_valid || !shown_valid {
            self.close();
        }
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.close();
        self.popup.unparent();
    }
}

struct Card {
    refresh_mhz: i32,
    anchor: glib::WeakRef<gtk::Widget>,
    id: String,
    started: Instant,
    dwell: Duration,
    content: gtk::Box,
    scroll: gtk::ScrolledWindow,
    tiles: Vec<Tile>,
    initial_count: usize,
    request: RefCell<Option<Rc<thumbnails::Request>>>,
}

struct Tile {
    window: RefCell<Window>,
    activate: gtk::Button,
    close: gtk::Button,
    title: gtk::Label,
    picture: Option<gtk::Picture>,
    attempted: Cell<bool>,
    bytes: Cell<usize>,
    used: Cell<Instant>,
}

// Keep whole tiles visible. On very narrow outputs leave the full width
// for the image and let the existing horizontal scroller handle overflow.
fn layout(available: i32, windows: i32) -> (i32, bool) {
    let fits = |space: i32| {
        ((space + GAP) / (WIDTH + GAP))
            .clamp(1, MAX_VISIBLE)
            .min(windows)
    };
    let controls = 2 * (NAV_WIDTH + GAP);
    if fits(available) < windows && available >= WIDTH + controls {
        (fits(available - controls), true)
    } else {
        (fits(available), false)
    }
}

fn step_window(adjustment: &gtk::Adjustment, forward: bool) {
    let step = f64::from(WIDTH + GAP);
    let position = adjustment.value() / step;
    let next = if forward {
        position.floor() + 1.0
    } else {
        position.ceil() - 1.0
    };
    adjustment.set_value(next * step);
}

fn add_navigation(content: &gtk::Box, scroll: &gtk::ScrolledWindow) {
    let adjustment = scroll.hadjustment();
    // A standard wheel moves by one window. Horizontal touchpad scrolling
    // remains native to the scroller.
    let wheel = gtk::EventControllerScroll::new(
        gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::DISCRETE,
    );
    let adj = adjustment.clone();
    wheel.connect_scroll(move |_, _, dy| {
        if dy == 0.0 {
            return glib::Propagation::Proceed;
        }
        step_window(&adj, dy > 0.0);
        glib::Propagation::Stop
    });
    content.add_controller(wheel);

    for (forward, icon, name) in [
        (false, "go-previous-symbolic", mark("Previous window")),
        (true, "go-next-symbolic", mark("Next window")),
    ] {
        let button = gtk::Button::from_icon_name(icon);
        button.add_css_class("uflinux-preview-nav");
        button.set_width_request(NAV_WIDTH);
        button.set_valign(gtk::Align::Center);
        button.set_tooltip_text(Some(&crate::tr(name)));
        button.update_property(&[gtk::accessible::Property::Label(&crate::tr(name))]);
        if forward {
            content.append(&button);
        } else {
            content.prepend(&button);
        }
        let adj = adjustment.clone();
        button.connect_clicked(move |_| step_window(&adj, forward));
        let weak = button.downgrade();
        let update = move |adj: &gtk::Adjustment| {
            if let Some(button) = weak.upgrade() {
                button.set_sensitive(if forward {
                    adj.value() + adj.page_size() < adj.upper() - 0.5
                } else {
                    adj.value() > adj.lower() + 0.5
                });
            }
        };
        update(&adjustment);
        adjustment.connect_changed(update.clone());
        adjustment.connect_value_changed(update);
    }
}

impl Card {
    fn new(
        owner: &Rc<Preview>,
        anchor: &gtk::Widget,
        group: &Group,
        started: Instant,
        dwell: Duration,
        enabled: bool,
    ) -> Rc<Self> {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, GAP);
        row.set_homogeneous(true);
        let content = gtk::Box::new(gtk::Orientation::Horizontal, GAP);
        content.add_css_class("uflinux-task-preview");
        let available = (owner.monitor.geometry().width() - 32).max(160);
        let (count, arrows) = layout(available, group.windows.len() as i32);
        let width = (count * (WIDTH + GAP) - GAP).min(available);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&row)
            .hscrollbar_policy(if arrows {
                gtk::PolicyType::External
            } else {
                gtk::PolicyType::Automatic
            })
            .vscrollbar_policy(gtk::PolicyType::Never)
            .min_content_width(width)
            .max_content_width(width)
            .propagate_natural_height(true)
            .build();
        content.append(&scroll);
        if arrows {
            add_navigation(&content, &scroll);
        }
        let tiles = group
            .windows
            .iter()
            .map(|window| Tile::new(owner, group, window, &row, enabled))
            .collect();
        let card = Rc::new(Self {
            refresh_mhz: owner.monitor.refresh_rate(),
            anchor: anchor.downgrade(),
            id: group.id.clone(),
            started,
            dwell,
            content,
            scroll,
            tiles,
            initial_count: count as usize,
            request: RefCell::default(),
        });
        if enabled && group.windows.len() > count as usize {
            let weak = Rc::downgrade(&card);
            card.scroll.hadjustment().connect_value_changed(move |_| {
                if let Some(card) = weak.upgrade() {
                    // A scroll can hide every tile in the current batch.
                    // Give the new viewport the capture slot immediately.
                    if card.request.borrow().is_some()
                        && card.tiles.iter().enumerate().any(|(i, t)| {
                            card.visible(i)
                                && t.picture.is_some()
                                && !t.attempted.get()
                                && !t.window.borrow().minimized
                        })
                    {
                        card.request.take();
                        for tile in &card.tiles {
                            if tile.bytes.get() == 0 {
                                tile.attempted.set(false);
                            }
                        }
                    }
                    card.capture_visible();
                }
            });
        }
        card
    }

    fn update(&self, group: &Group) -> bool {
        for tile in &self.tiles {
            let mut current = tile.window.borrow_mut();
            let Some(live) = group
                .windows
                .iter()
                .find(|w| w.id == current.id && w.app_id == current.app_id)
            else {
                return false;
            };
            // The taskbar owns focus feedback. Keep only the fields used for
            // capture and display up to date without copying the whole window.
            if live.title != current.title {
                tile.set_title(group, live);
                current.title.clone_from(&live.title);
            }
            if live.identifier != current.identifier {
                current.identifier.clone_from(&live.identifier);
            }
            current.minimized = live.minimized;
        }
        true
    }

    fn visible(&self, index: usize) -> bool {
        let adjustment = self.scroll.hadjustment();
        if adjustment.page_size() <= 0.0 {
            return index < self.initial_count;
        }
        let x = index as f64 * f64::from(WIDTH + GAP) - adjustment.value();
        x < adjustment.page_size() && x + f64::from(WIDTH) > 0.0
    }

    fn capture_visible(self: &Rc<Self>) {
        if self.request.borrow().is_some() {
            return;
        }
        let targets = self
            .tiles
            .iter()
            .enumerate()
            .filter(|(index, tile)| {
                tile.picture.is_some()
                    && !tile.attempted.get()
                    && !tile.window.borrow().minimized
                    && self.visible(*index)
            })
            .take(MAX_VISIBLE as usize)
            .map(|(_, tile)| {
                tile.attempted.set(true);
                tile.window.borrow().clone()
            })
            .collect::<Vec<_>>();
        if targets.is_empty() {
            return;
        }
        let (request, rx) = thumbnails::start(targets, self.refresh_mhz);
        let request = Rc::new(request);
        let batch = Rc::downgrade(&request);
        self.request.replace(Some(request));
        // No strong reference across recv(). Dropping a card cancels the
        // request and a queued result cannot paint into its replacement.
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            while let Ok(image) = rx.recv().await {
                let Some(card) = weak.upgrade() else { return };
                if batch.upgrade().is_none() {
                    return;
                }
                card.paint(image);
            }
            if let Some(card) = weak.upgrade()
                && batch.upgrade().is_some()
            {
                card.request.take();
                card.capture_visible();
            }
        });
    }

    fn paint(self: &Rc<Self>, image: thumbnails::Image) {
        let Some(tile) = self.tiles.iter().find(|tile| {
            let window = tile.window.borrow();
            image.matches(&window)
        }) else {
            return;
        };
        let Some(picture) = &tile.picture else { return };
        let budget = if settings_core::memory::pressure() {
            2
        } else if crate::low_memory() {
            4
        } else {
            8
        } * 1024
            * 1024;
        let cards = CARDS.with(|registry| {
            let mut list = registry.borrow_mut();
            list.retain(|c| c.strong_count() > 0);
            if !list.iter().any(|c| c.as_ptr() == Rc::as_ptr(self)) {
                list.push(Rc::downgrade(self));
            }
            list.iter().filter_map(Weak::upgrade).collect::<Vec<_>>()
        });
        let mut total = image.pixels.len();
        let mut local_count = 1;
        let mut hidden = Vec::new();
        for card in &cards {
            for (i, other) in card.tiles.iter().enumerate() {
                if std::ptr::eq(other, tile) || other.bytes.get() == 0 {
                    continue;
                }
                let local = Rc::ptr_eq(self, card);
                local_count += usize::from(local);
                total += other.bytes.get();
                if card.visible(i) {
                    other.used.set(Instant::now());
                } else {
                    hidden.push((local, other));
                }
            }
        }
        // Retain the eight-image cap per card as well as the shared byte cap.
        hidden.sort_by_key(|(local, t)| (local_count > 8 && !local, t.used.get()));
        for (local, old) in hidden {
            if total <= budget && local_count <= 8 {
                break;
            }
            local_count -= usize::from(local);
            if let Some(picture) = &old.picture {
                picture.set_paintable(None::<&gdk::Texture>);
                picture.set_visible(false);
                old.attempted.set(false);
                total -= old.bytes.replace(0);
            }
        }
        if total > budget {
            return;
        }
        tile.bytes.set(image.pixels.len());
        tile.used.set(Instant::now());
        let bytes = glib::Bytes::from_owned(image.pixels);
        let texture = gdk::MemoryTexture::new(
            image.width,
            image.height,
            gdk::MemoryFormat::R8g8b8a8,
            &bytes,
            image.width as usize * 4,
        );
        picture.set_paintable(Some(&texture));
        picture.set_visible(true);
    }
}

impl Tile {
    fn new(
        owner: &Rc<Preview>,
        group: &Group,
        window: &Window,
        row: &gtk::Box,
        enabled: bool,
    ) -> Self {
        let icon = |size| {
            let image = gtk::Image::new();
            image.set_pixel_size(size);
            if let Ok(gicon) = gio::Icon::for_string(&group.icon) {
                image.set_from_gicon(&gicon);
            } else {
                image.set_icon_name(Some("application-x-executable"));
            }
            image
        };
        // A single activation target includes the icon, title, image and
        // quiet space between them. The close button is a separate sibling.
        let tile = gtk::Overlay::new();
        tile.set_width_request(WIDTH);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let activate = gtk::Button::builder().child(&body).build();
        activate.add_css_class("uflinux-preview-tile");
        tile.set_child(Some(&activate));
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        header.set_height_request(28);
        header.set_margin_start(4);
        header.set_margin_end(34);
        header.append(&icon(18));
        let title = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(1)
            .single_line_mode(true)
            .build();
        title.set_has_tooltip(true);
        title.connect_query_tooltip(|label, _, _, _, tooltip| {
            if !label.layout().is_ellipsized() {
                return false;
            }
            tooltip.set_text(Some(&label.text()));
            true
        });
        header.append(&title);
        body.append(&header);
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("uflinux-preview-close");
        close.set_halign(gtk::Align::End);
        close.set_valign(gtk::Align::Start);
        close.set_margin_top(6);
        close.set_margin_end(6);
        close.set_tooltip_text(Some(&crate::tr("Close window")));
        tile.add_overlay(&close);
        let id = window.id;
        for (button, command) in [
            (&activate, Command::Activate(id)),
            (&close, Command::Close(id)),
        ] {
            let weak = Rc::downgrade(owner);
            button.connect_clicked(move |_| {
                let Some(owner) = weak.upgrade() else { return };
                owner.close();
                if let Some(panel) = owner.panel.upgrade() {
                    if let Some(tracker) = panel.tracker.borrow_mut().as_mut() {
                        let _ = tracker.send(command);
                    }
                }
            });
        }
        let picture = enabled.then(|| {
            // The overlay determines the size independently of the texture.
            // Neither late frames nor portrait windows can resize the popup.
            let frame = gtk::Overlay::new();
            frame.set_size_request(256, 144);
            frame.set_overflow(gtk::Overflow::Hidden);
            frame.add_css_class("uflinux-preview-image");
            let fallback = icon(48);
            frame.set_child(Some(&fallback));
            let picture = gtk::Picture::new();
            picture.set_content_fit(gtk::ContentFit::Contain);
            picture.set_can_shrink(true);
            picture.set_visible(false);
            picture.connect_visible_notify(move |p| {
                fallback.set_opacity(if p.get_visible() { 0.0 } else { 1.0 })
            });
            frame.add_overlay(&picture);
            body.append(&frame);
            picture
        });
        row.append(&tile);
        let result = Self {
            window: RefCell::new(window.clone()),
            activate,
            close,
            title,
            picture,
            attempted: Cell::new(false),
            bytes: Cell::new(0),
            used: Cell::new(Instant::now()),
        };
        result.set_title(group, window);
        result
    }

    fn set_title(&self, group: &Group, window: &Window) {
        let title = if window.title.is_empty() {
            &group.name
        } else {
            &window.title
        };
        self.title.set_text(title);
        self.activate
            .update_property(&[gtk::accessible::Property::Label(title)]);
        let close = crate::tr("Close {title}").replace("{title}", title);
        self.close
            .update_property(&[gtk::accessible::Property::Label(&close)]);
        if let Some(picture) = &self.picture {
            let preview = crate::tr("Preview of {title}").replace("{title}", title);
            picture.update_property(&[gtk::accessible::Property::Label(&preview)]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_only_takes_space_when_needed() {
        assert_eq!(layout(1248, 1), (1, false));
        assert_eq!(layout(1248, 4), (4, false));
        assert_eq!(layout(1248, 6), (4, true));
        assert_eq!(layout(800, 5), (2, true));
        assert_eq!(layout(320, 3), (1, false));
    }
}
