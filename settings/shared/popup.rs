//! Shared monitor selection and visual treatment for desktop popup cards.
use gtk::prelude::*;
use gtk4_layer_shell::LayerShell;

/// Paint the same surface on overlay cards and on the GTK node that frames a popover.
pub const CSS: &str = "
/* Taskbar menus map fully visible, independent of application motion.
   Leave button feedback, previews and the dock's own transitions intact. */
.uflinux-start-menu.start-shell, .status-shell, .uflinux-popup-card,
popover.uflinux-clock-popup, popover.uflinux-clock-popup > contents {
    animation: none;
    transition: none;
}
.uflinux-panel,
.uflinux-popup-card,
popover.uflinux-popup-surface > contents {
    background: var(--window-bg-color, @theme_bg_color);
    color: var(--window-fg-color, @theme_fg_color);
}
.uflinux-popup-card,
popover.uflinux-popup-surface > contents {
    border: none;
    border-radius: 14px;
    padding: 12px;
    box-shadow: 0 4px 16px alpha(black, 0.20);
    outline: 1px solid var(--border-color);
    outline-offset: -1px;
}
";

/// Comfortably longer than GTK's tooltip hover timeout, which is 500 ms and
/// drops to 60 ms once tooltip browse mode is on. See
/// [manage_popup_surface] for why the release has to wait that long.
const SURFACE_RELEASE_DELAY: std::time::Duration = std::time::Duration::from_millis(600);

/// Release a hidden popup window's Wayland surface, renderer and full-output
/// back buffer, which unmapping alone keeps for the whole session. Install
/// this once when creating the window.
///
/// The unrealize is deferred rather than done inline, for two GTK defects
/// that only surface (`gtk_native_get_surface() == NULL`) once a window is
/// unrealized while it is still alive:
///
/// * The tooltip object is per display and holds a *weak* reference to the
///   window widget, never to its surface. Any pointer motion over the window
///   arms a one-shot popup timer for up to 500 ms (`tooltip_popup_timeout`,
///   `gtktooltip.c`) and unmap does not cancel it, because `_gtk_tooltip_hide`
///   only acts on a tooltip that was actually shown. Unrealizing immediately
///   therefore leaves that timer pointing at a destroyed surface and it fires
///   from the main loop against NULL. Waiting past the timeout means the
///   pending timer runs while the surface is still up, and an unmapped window
///   receives no further motion to arm another one.
/// * Each application window's AT-SPI context carries a `notify::realized`
///   handler (`set_a11y_properties`, `gtkapplication-wayland.c`) that reads the
///   window's current surface without a NULL guard and is never disconnected.
///   Once the window is unrealized, a later context re-realize — triggered when
///   an assistive technology queries the hidden window — runs it against NULL.
///   Dropping the handler as the surface goes away covers that; GTK registers
///   it again, and re-publishes the a11y properties, on the next realize.
///
/// Each hide needs a full grace period. A timer from a previous hide could
/// fire just after a quick reopen and close, before the new tooltip timeout.
pub fn manage_popup_surface(window: &gtk::ApplicationWindow) {
    let pending = std::rc::Rc::new(std::cell::Cell::new(None::<glib::SourceId>));
    // GTK 4.24 can run a motion-only frame after a Wayland popup unmaps.
    // Without an after-paint phase its timings remain PREPARING when the
    // next configure thaws the clock. Finish that frame without a redraw.
    if gtk::minor_version() == 24 && gtk4_layer_shell::is_supported() {
        window.connect_realize(|window| {
            if let Some(clock) = window.frame_clock() {
                let target = window.downgrade();
                clock.connect_flush_events(move |clock| {
                    if target.upgrade().is_some_and(|w| !w.is_mapped()) {
                        clock.request_phase(gtk::gdk::FrameClockPhase::AFTER_PAINT);
                    }
                });
            }
        });
    }
    window.connect_unrealize(detach_surface_accessibility);
    window.connect_visible_notify(move |window| {
        if let Some(id) = pending.take() {
            id.remove();
        }
        if window.is_visible() || !window.is_realized() {
            return;
        }
        let target = window.downgrade();
        let timer = pending.clone();
        pending.set(Some(glib::timeout_add_local_once(
            SURFACE_RELEASE_DELAY,
            move || {
                timer.take();
                if let Some(window) = target.upgrade()
                    && !window.is_visible()
                    && window.is_realized()
                {
                    gtk::prelude::WidgetExt::unrealize(&window);
                }
            },
        )));
    });
}

/// A monitor can disappear before the delayed release runs. In that case
/// the layer shell unrealizes the window itself.
fn detach_surface_accessibility(window: &gtk::ApplicationWindow) {
    unsafe {
        // The context is only present when accessibility is active; with
        // GTK_A11Y=none there is no handler to drop and no abort to avoid.
        let context = gtk::ffi::gtk_accessible_get_at_context(window.as_ptr().cast());
        if !context.is_null() {
            let signal = glib::gobject_ffi::g_signal_lookup(
                c"notify".as_ptr(),
                glib::translate::IntoGlib::into_glib(glib::Type::OBJECT),
            );
            let detail = glib::ffi::g_quark_from_static_string(c"realized".as_ptr());
            glib::gobject_ffi::g_signal_handlers_disconnect_matched(
                context.cast(),
                glib::gobject_ffi::G_SIGNAL_MATCH_ID
                    | glib::gobject_ffi::G_SIGNAL_MATCH_DETAIL
                    | glib::gobject_ffi::G_SIGNAL_MATCH_DATA,
                signal,
                detail,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                window.as_ptr().cast(),
            );
            glib::gobject_ffi::g_object_unref(context.cast());
        }
    }
}

pub const PANEL_HEIGHT: i32 = 40;
pub const PANEL_GAP: i32 = 8;
/// Full-output overlays include the panel in their allocation.
pub const PANEL_INSET: i32 = PANEL_HEIGHT + PANEL_GAP;

pub fn select_monitor(window: &gtk::ApplicationWindow, output: &str) -> Option<gtk::gdk::Monitor> {
    let display = gtk::gdk::Display::default()?;
    let monitors = display.monitors();
    let mut first = None;
    for index in 0..monitors.n_items() {
        if let Some(monitor) = monitors.item(index).and_downcast::<gtk::gdk::Monitor>() {
            if first.is_none() {
                first = Some(monitor.clone());
            }
            if !output.is_empty() && monitor.connector().as_deref() == Some(output) {
                if gtk4_layer_shell::is_supported() {
                    window.set_monitor(Some(&monitor));
                }
                return Some(monitor);
            }
        }
    }
    first
}

/// Leave the bar interactive while capturing clicks outside a popup card.
pub fn set_input_region(
    surface: &gtk::gdk::Surface,
    width: i32,
    height: i32,
    prefs: &settings_core::desktop::Desktop,
    panel_span: Option<(i32, i32)>,
) {
    let [bottom, left, right, top] = prefs.insets();
    let region = gtk::cairo::Region::create_rectangle(&gtk::cairo::RectangleInt::new(
        left,
        top,
        (width - left - right).max(0),
        (height - top - bottom).max(0),
    ));
    if let Some((x, span)) = panel_span
        && prefs.panel() == settings_core::desktop::Edge::Bottom
    {
        let _ = region.union_rectangle(&gtk::cairo::RectangleInt::new(
            x,
            height - bottom,
            span.min((width - x).max(0)),
            bottom,
        ));
    }
    surface.set_input_region(Some(&region));
}

pub fn position(card: &gtk::Box, prefs: &settings_core::desktop::Desktop, quick: bool) {
    use gtk::Align::*;
    use settings_core::desktop::{Edge, Layout};
    let [b, l, r, t] = prefs.insets();
    let edge = prefs.panel();
    let centered = !quick && prefs.layout == Layout::Eleven;
    card.set_margin_bottom(b + 8);
    card.set_margin_top(t + 8);
    card.set_margin_start(l + 8);
    card.set_margin_end(r + 8);
    card.set_halign(if centered && !edge.vertical() {
        Center
    } else if edge == Edge::Right || (quick && edge != Edge::Left) {
        End
    } else {
        Start
    });
    card.set_valign(if centered && edge.vertical() {
        Center
    } else if edge == Edge::Top || (edge.vertical() && !quick) {
        Start
    } else {
        End
    });
}
