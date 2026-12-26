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
    let mask = !lock
        && START.with(|initial| {
            (initial.transparent(true) && !choice.transparent(glass))
                || (initial.base() >= 7 && choice.base() < 7)
                || (choice.stock() && (!initial.stock() || initial.accent != 0))
        });
    let mut css = if hc {
        String::new()
    } else {
        choice.live_css(dark, glass, mask)
    };
    if !lock {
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
        if !choice.stock() || choice.accent != 0 {
            css.push_str(".signin avatar, .signin avatar > widget, .signin avatar > widget > label {background-color: var(--accent-bg-color);color:var(--accent-fg-color);}")
        }
    }
    PROVIDER.with(|p| p.load_from_string(&css));
}
