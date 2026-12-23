use settings_core::theme::{self, Choice};

pub fn apply(choice: &Choice, dark: bool, glass: bool, lock: bool, hc: bool) {
    thread_local! {
        static PROVIDER: gtk::CssProvider = {
            let provider = gtk::CssProvider::new();
            if let Some(display) = gtk::gdk::Display::default() {
                gtk::style_context_add_provider_for_display(
                    &display, &provider, gtk::STYLE_PROVIDER_PRIORITY_USER + 1,
                );
            }
            provider
        };
        // GtkSettings reads gtk.css once at launch. Remember if it contained a
        // previous palette that must be masked on subsequent switches to stock.
        static START: Choice = theme::Preferences::load().choice;
    }
    let blur = glass && choice.blur && !hc;
    let mask =
        !lock && choice.stock() && START.with(|initial| !initial.stock() || initial.accent != 0);
    let mut css = if hc {
        String::new()
    } else {
        choice.live_css(dark, blur, mask)
    };
    if !lock {
        if !blur && START.with(|initial| initial.blur) {
            css.push_str("popover > contents { background-color: var(--popover-bg-color); backdrop-filter: none; }
                headerbar:not(.flat) { background-color: var(--headerbar-bg-color); backdrop-filter: none; }");
        }
        if blur {
            css.push_str(".uflinux-panel, .uflinux-popup-card, popover.uflinux-popup-surface > contents, .uflinux-notification-card, .uflinux-osd-card {background-color: alpha(var(--window-bg-color), .84); backdrop-filter: blur(12px);}");
        }
        for (class, p) in [
            ("dark", choice.palette(true)),
            ("light", choice.palette(false)),
        ] {
            let sel = format!(".appearance-sample.appearance-{class}");
            css.push_str(&format!(
                "{sel} {{background:{}; color:{};}}
                {sel} .appearance-sample-header {{background:{};}}
                {sel} .appearance-sample-sidebar {{background:{};}}
                {sel} .appearance-sample-content {{background:{}; box-shadow: inset 0 -4px {};}}",
                String::from(p.window),
                String::from(p.text),
                String::from(p.header),
                String::from(p.sidebar),
                String::from(p.view),
                String::from(p.accent)
            ));
        }
    } else {
        if blur {
            css.push_str(".setup-panel.signin {background-color: alpha(var(--window-bg-color), .90); backdrop-filter: blur(12px);}")
        }
        if !choice.stock() || choice.accent != 0 {
            css.push_str(".signin avatar, .signin avatar > widget, .signin avatar > widget > label {background-color: var(--accent-bg-color);color:var(--accent-fg-color);}")
        }
    }
    PROVIDER.with(|p| p.load_from_string(&css));
}
