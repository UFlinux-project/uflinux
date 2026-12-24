//! Layer-shell surfaces for the capture overlay and shutter flash.
use gtk::gdk;
use gtk::prelude::*;
use gtk4_layer_shell::{Edge, Layer, LayerShell};

pub use gtk4_layer_shell::KeyboardMode as Keyboard;

const CSS: &str = "
window.uflinux-capture { background: transparent; box-shadow: none; }
.uflinux-capture-dim { background: alpha(black, .40); }
.uflinux-capture-dim.selected-monitor { background: alpha(black, .08); box-shadow: inset 0 0 0 3px @theme_selected_bg_color; }
.uflinux-capture-card, .capture-hint {
    background: @theme_bg_color; color: @theme_fg_color;
    border: 1px solid alpha(@theme_fg_color, .16);
    border-radius: 23px; padding: 10px;
    box-shadow: 0 6px 26px alpha(black, .28);
}
.capture-hint { padding: 8px 18px; font-weight: 600; }
.uflinux-capture-card button {
    background: transparent; box-shadow: none; border: none; border-radius: 14px;
    min-width: 32px; min-height: 32px; padding: 6px; color: @theme_fg_color;
}
.uflinux-capture-card button:hover { background: alpha(@theme_fg_color, .085); }
.uflinux-capture-card button:checked {
    background: alpha(@theme_selected_bg_color, .19);
    box-shadow: inset 0 0 0 1px alpha(@theme_selected_bg_color, .36);
}
.uflinux-capture-card button:checked image { color: @theme_selected_bg_color; }
.capture-toolbar separator { margin: 8px 3px; background: alpha(@theme_fg_color,.16); }
.capture-toolbar button.target { min-width: 66px; padding: 7px 5px; font-size: .9em; font-weight: 600; }
.capture-toolbar button.shutter {
    border-radius: 50%; min-width: 38px; min-height: 38px; padding: 4px; margin: 0 5px;
    border: 2px solid @theme_selected_bg_color;
}
.capture-toolbar button.shutter .shutter-core { border-radius: 50%; background: @theme_selected_bg_color; }
.capture-toolbar button.shutter.video { border-color: #ef3547; }
.capture-toolbar button.shutter.video .shutter-core { background: #ef3547; }
.capture-toolbar button.shutter:disabled { opacity: .43; }
.capture-toolbar button.shutter:hover .shutter-core { filter: brightness(1.13); }
";

pub fn popup(window: &gtk::Window, monitor: &gdk::Monitor, keyboard: Keyboard) {
    window.set_decorated(false);
    let geometry = monitor.geometry();
    window.set_default_size(geometry.width(), geometry.height());
    window.add_css_class("uflinux-capture");
    if !gtk4_layer_shell::is_supported() {
        window.set_focusable(keyboard != Keyboard::None);
        window.fullscreen_on_monitor(monitor);
    } else {
        window.init_layer_shell();
        window.set_namespace(Some("uflinux-screencapture"));
        window.set_layer(Layer::Overlay);
        window.set_exclusive_zone(-1);
        for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
            window.set_anchor(edge, true);
        }
        window.set_keyboard_mode(keyboard);
        window.set_monitor(Some(monitor));
    }
    let weak = window.downgrade();
    monitor.connect_invalidate(move |_| {
        if let Some(window) = weak.upgrade() {
            window.close();
        }
    });
}

pub fn add_css() {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let provider = gtk::CssProvider::new();
    provider.load_from_string(CSS);
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

/// The monitor under the pointer when GDK knows its surface, or the first output.
pub fn pointed_monitor() -> Option<gdk::Monitor> {
    let display = gdk::Display::default()?;
    if let Some(surface) = display
        .default_seat()
        .and_then(|seat| seat.pointer())
        .and_then(|pointer| pointer.surface_at_position().0)
    {
        if let Some(monitor) = display.monitor_at_surface(&surface) {
            return Some(monitor);
        }
    }
    let monitors = display.monitors();
    (0..monitors.n_items())
        .filter_map(|index| monitors.item(index).and_downcast::<gdk::Monitor>())
        .find(|monitor| monitor.is_valid())
}
