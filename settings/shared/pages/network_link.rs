//! Connected rows own their samples. A hidden tab, a closed panel or a
//! recycled list item must not keep polling or receive an old result.
use super::tr;
use gtk::prelude::*;
use gtk::{gio, glib};
use settings_core::Service;
use std::{cell::RefCell, ffi::CString, rc::Rc};

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Link {
    rate: u32, // 100 kbit/s
    twisted_pair: u32,
    generation: u32,
    bands: u32,
}

unsafe extern "C" {
    fn uflinux_link_info(name: *const libc::c_char, wifi: libc::c_int, out: *mut Link);
}

fn read(name: &CString, wifi: bool) -> Link {
    let mut link = Link::default();
    // The native helper reads the NUL-terminated name and writes only this
    // fixed-size result. Neither pointer escapes the call.
    unsafe { uflinux_link_info(name.as_ptr(), wifi.into(), &mut link) };
    link
}

pub(super) fn rate_label(rate: u32) -> String {
    let (divisor, unit) = if rate >= 10_000 {
        (10_000, "Gbps")
    } else {
        (10, "Mbps")
    };
    let digits = if rate.is_multiple_of(divisor) {
        0
    } else if rate.is_multiple_of(divisor / 10) {
        1
    } else {
        2
    };
    let value = uflinux_locale::format::number(rate as f64 / divisor as f64, digits);
    format!("{value} {unit}")
}

impl Link {
    fn mode(self, wifi: bool) -> String {
        if !wifi {
            return if self.twisted_pair == 0 {
                ""
            } else {
                match self.rate {
                    100 => "10BASE-T",
                    1000 => "100BASE-TX",
                    10_000 => "1000BASE-T",
                    25_000 => "2.5GBASE-T",
                    50_000 => "5GBASE-T",
                    100_000 => "10GBASE-T",
                    _ => "",
                }
            }
            .into();
        }
        let band = ["2.4", "5", "6", "60"]
            .into_iter()
            .enumerate()
            .filter_map(|(bit, name)| (self.bands & (1 << bit) != 0).then_some(name))
            .collect::<Vec<_>>()
            .join(" + ");
        let standard = match self.generation {
            7 => "Wi-Fi 7 (be)",
            6 if self.bands & 4 != 0 => "Wi-Fi 6E (ax)",
            6 => "Wi-Fi 6 (ax)",
            5 => "Wi-Fi 5 (ac)",
            4 => "Wi-Fi 4 (n)",
            _ if !band.is_empty() => "Wi-Fi",
            _ => "",
        };
        if band.is_empty() {
            standard.into()
        } else {
            format!("{standard} {band} GHz")
        }
    }

    fn markup(self, wifi: bool, details: &str, compact: bool) -> String {
        let mut line = format!("<b>{}</b>", glib::markup_escape_text(&tr("Connected")));
        let mode = self.mode(wifi);
        if !mode.is_empty() {
            line.push_str(" –\u{a0}");
            line.push_str(&mode);
        }
        if self.rate > 0 {
            line.push_str(" –\u{a0}");
            line.push_str(&rate_label(self.rate).replace(' ', "\u{a0}"));
        }
        if !details.is_empty() {
            line.push('\n');
            line.push_str(&glib::markup_escape_text(details));
        }
        if compact {
            // Use one size for both lines and never hyphenate an IP address.
            format!(r#"<span size="small" insert_hyphens="false">{line}</span>"#)
        } else {
            line
        }
    }
}

pub(super) fn bind(label: &gtk::Label, service: &Service, details: &str, compact: bool) {
    if compact {
        label.set_ellipsize(gtk::pango::EllipsizeMode::None);
        label.set_wrap(true);
        label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        label.set_max_width_chars(28);
        label.set_has_tooltip(false);
    }
    watch(label, service, details, compact, |label, text| {
        label.set_markup(text)
    });
}

pub(super) fn watch<W: IsA<gtk::Widget>>(
    widget: &W,
    service: &Service,
    details: &str,
    compact: bool,
    render: fn(&W, &str),
) {
    let wifi = service.kind == "wifi";
    render(widget, &Link::default().markup(wifi, details, compact));
    if service.interface.is_empty() || (!wifi && service.kind != "ethernet") {
        return;
    }
    let Ok(name) = CString::new(service.interface.as_str()) else {
        return;
    };
    let details = details.to_owned();
    let pending = Rc::new(RefCell::new(None::<glib::JoinHandle<()>>));
    let task = pending.clone();
    widget.connect_map(move |widget| {
        let target = widget.downgrade();
        let interface = name.clone();
        let details = details.clone();
        let handle = glib::spawn_future_local(async move {
            let mut last = None;
            loop {
                let name = interface.clone();
                let Ok(link) = gio::spawn_blocking(move || read(&name, wifi)).await else {
                    break;
                };
                if last != Some(link) {
                    let Some(widget) = target.upgrade() else {
                        break;
                    };
                    render(&widget, &link.markup(wifi, &details, compact));
                    last = Some(link);
                }
                glib::timeout_future_seconds(5).await;
            }
        });
        task.replace(Some(handle));
    });
    widget.connect_unmap(move |_| {
        if let Some(task) = pending.take() {
            task.abort();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wired_mode_requires_matching_media() {
        let mut link = Link {
            rate: 1000,
            ..Default::default()
        };
        assert_eq!(link.mode(false), "");
        link.twisted_pair = 1;
        assert_eq!(link.mode(false), "100BASE-TX");
        assert_eq!(rate_label(link.rate), "100 Mbps");
        link.rate = 10_000;
        assert_eq!(link.mode(false), "1000BASE-T");
        assert_eq!(rate_label(link.rate), "1 Gbps");
    }

    #[test]
    fn wifi_shows_reported_generation_band_and_rate_independently() {
        let mut link = Link {
            rate: 460_000,
            generation: 7,
            bands: 2,
            ..Default::default()
        };
        assert_eq!(link.mode(true), "Wi-Fi 7 (be) 5 GHz");
        assert_eq!(rate_label(link.rate), "46 Gbps");
        link.bands |= 4;
        assert_eq!(link.mode(true), "Wi-Fi 7 (be) 5 + 6 GHz");
        link.generation = 6;
        link.bands = 4;
        assert_eq!(link.mode(true), "Wi-Fi 6E (ax) 6 GHz");
        link.bands = 1;
        assert_eq!(link.mode(true), "Wi-Fi 6 (ax) 2.4 GHz");
        let text = Link::default().markup(true, "A&B", false);
        assert!(text.ends_with("</b>\nA&amp;B"));
        assert!(!text.contains("bps"));
    }
}
